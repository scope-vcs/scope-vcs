use super::*;
use super::{build::git_object_field, index::ProjectionIndex};
use crate::runtime_budgets::RuntimeBudgets;
use scope_domain::views::{ViewId, ZoneId};
use scope_domain::{
    content::SourceBlob,
    content_ref::ContentRef,
    policy::ScopePath,
    projection::{ProjectedChange, ProjectedCommit},
};
use scope_git::GitTreePath;
use std::fs;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
struct ProjectionTreeFile {
    bytes: Vec<u8>,
    git_file_mode: String,
}
fn write_projection_tree(
    repo: &FsPath,
    index_path: &FsPath,
    files: &BTreeMap<GitTreePath, ProjectionTreeFile>,
) -> Result<String, ApiError> {
    let changes = files
        .iter()
        .map(|(path, file)| {
            let mut change = projected_change(
                &format!("/{path}"),
                std::str::from_utf8(&file.bytes).unwrap(),
            );
            change
                .new_content
                .as_mut()
                .unwrap()
                .git_file_mode
                .clone_from(&file.git_file_mode);
            change
        })
        .collect::<Vec<_>>();
    let mut index = ProjectionIndex::new(repo, index_path, None)?;
    index.apply(&changes, &|blob| Ok(blob.sha256.as_bytes().to_vec()))?;
    index.tree()
}

#[test]
fn generated_projection_preserves_a_leading_quote_in_a_file_name() {
    let root = std::env::temp_dir().join(format!(
        "scope-quoted-projection-path-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let projection = Projection {
        repo_id: "repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![ProjectedCommit {
            projected_id: "generated-base".to_string(),
            logical_commit_id: "logical-base".to_string(),
            visibility_change_set_id: None,
            parent_projected_id: None,
            author: Some("owner".to_string()),
            message: "base".to_string(),
            changes: vec![projected_change("/\"quoted.txt", "quoted\n")],
            materialization: ProjectionMaterialization::Generate,
        }],
    };

    let repo = projection_bare_repo_with_loader(
        &root,
        &test_incarnation(),
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
        None,
        |blob| Ok(blob.sha256.as_bytes().to_vec()),
    )
    .unwrap();
    let paths = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(&repo)
            .arg("ls-tree")
            .arg("-r")
            .arg("--name-only")
            .arg("-z")
            .arg("refs/heads/main"),
        None,
    )
    .unwrap();

    assert_eq!(paths, b"\"quoted.txt\0");
    crate::git::storage::remove_dir_if_exists(&root).unwrap();
}

#[test]
fn materializing_a_reserved_path_fails_at_its_projection_identity() {
    let projection = Projection {
        repo_id: "repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![ProjectedCommit {
            projected_id: "generated-base".to_string(),
            logical_commit_id: "logical-base".to_string(),
            visibility_change_set_id: None,
            parent_projected_id: None,
            author: Some("owner".to_string()),
            message: "base".to_string(),
            changes: vec![projected_change("/vendor/.GiT/config", "malicious\n")],
            materialization: ProjectionMaterialization::Generate,
        }],
    };

    let identity_error = scope_git::projection_head_oid(&projection)
        .unwrap_err()
        .to_string();
    let Err(materialization_error) = IdentifiedProjection::of(&projection) else {
        panic!("a reserved path must not receive a projection identity");
    };

    assert_eq!(materialization_error.operator_diagnostic(), identity_error);
    assert_eq!(
        materialization_error.public_message(),
        "Scope hit an internal error."
    );
    assert!(identity_error.contains("reserved .git component"));
}

#[tokio::test]
async fn native_commit_is_reused_exactly_and_tree_corruption_fails_closed() {
    let root = std::env::temp_dir().join(format!(
        "scope-native-projection-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let source = root.join("source.git");
    let cache = root.join("cache");
    fs::create_dir_all(&cache).unwrap();
    git_command_output(
        Command::new("git").arg("init").arg("--bare").arg(&source),
        None,
    )
    .unwrap();

    let source_index = root.join("source.index");
    let source_tree = BTreeMap::from([(
        projection_tree_path("/README.md"),
        ProjectionTreeFile {
            bytes: b"base\n".to_vec(),
            git_file_mode: "100644".to_string(),
        },
    )]);
    let base_tree = write_projection_tree(&source, &source_index, &source_tree).unwrap();
    let base_oid = git_commit_tree(&source, &base_tree, None, "base\n")
        .unwrap()
        .trim()
        .to_string();
    let mut native_files = source_tree.clone();
    native_files.insert(
        projection_tree_path("/request.txt"),
        ProjectionTreeFile {
            bytes: b"contributor\n".to_vec(),
            git_file_mode: "100644".to_string(),
        },
    );
    let native_tree = write_projection_tree(&source, &source_index, &native_files).unwrap();
    let native_oid = git_commit_tree(&source, &native_tree, Some(&base_oid), "contributor\n")
        .unwrap()
        .trim()
        .to_string();
    let mut private_files = source_tree.clone();
    private_files.insert(
        projection_tree_path("/secret.txt"),
        ProjectionTreeFile {
            bytes: b"private\n".to_vec(),
            git_file_mode: "100644".to_string(),
        },
    );
    let private_tree = write_projection_tree(&source, &source_index, &private_files).unwrap();
    let private_oid = git_commit_tree(&source, &private_tree, Some(&base_oid), "private\n")
        .unwrap()
        .trim()
        .to_string();
    let secret_blob_oid = String::from_utf8(
        git_command_output(
            Command::new("git")
                .arg("--git-dir")
                .arg(&source)
                .arg("rev-parse")
                .arg(format!("{private_tree}:secret.txt")),
            None,
        )
        .unwrap(),
    )
    .unwrap()
    .trim()
    .to_string();
    let mut canonical_merge_files = private_files;
    canonical_merge_files.insert(
        projection_tree_path("/request.txt"),
        ProjectionTreeFile {
            bytes: b"contributor\n".to_vec(),
            git_file_mode: "100644".to_string(),
        },
    );
    let canonical_merge_tree =
        write_projection_tree(&source, &source_index, &canonical_merge_files).unwrap();
    let canonical_merge_oid =
        merge_commit(&source, &canonical_merge_tree, [&private_oid, &native_oid]);
    let side_parent_oid = merge_commit(&source, &native_tree, [&base_oid, &private_oid]);
    git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(&source)
            .arg("update-ref")
            .arg(format!("refs/heads/{DEFAULT_GIT_BRANCH}"))
            .arg(&canonical_merge_oid),
        None,
    )
    .unwrap();

    let generated = ProjectedCommit {
        projected_id: "generated-base".to_string(),
        logical_commit_id: "logical-base".to_string(),
        visibility_change_set_id: None,
        parent_projected_id: None,
        author: Some("owner".to_string()),
        message: "base".to_string(),
        changes: vec![projected_change("/README.md", "base\n")],
        materialization: ProjectionMaterialization::Generate,
    };
    let preserved = ProjectedCommit {
        projected_id: native_oid.clone(),
        logical_commit_id: "logical-request".to_string(),
        visibility_change_set_id: None,
        parent_projected_id: Some(base_oid.clone()),
        author: None,
        message: "contributor".to_string(),
        changes: vec![projected_change("/request.txt", "contributor\n")],
        materialization: ProjectionMaterialization::PreserveGitCommit {
            oid: native_oid.clone(),
            parent_oids: vec![base_oid.clone()],
            tree_oid: native_tree.clone(),
        },
    };
    let projection = Projection {
        repo_id: "repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![generated, preserved],
    };

    let engine = crate::git::repository_engine::RepositoryEngine::for_tests(
        cache.clone(),
        100 * 1024 * 1024,
    )
    .unwrap();
    let incarnation = RepositoryIncarnation::new("repo", "repoi_native").unwrap();
    let repo = projection_bare_repo_with_loader(
        &cache,
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        Some(&source),
        None,
        |blob| Ok(blob.sha256.as_bytes().to_vec()),
    )
    .unwrap();
    assert_eq!(
        git_object_field(&repo, "refs/heads/main", "%H").unwrap(),
        native_oid
    );
    for hidden_oid in [&private_oid, &secret_blob_oid, &canonical_merge_oid] {
        assert!(!git_object_exists(&repo, hidden_oid));
    }
    assert!(!repo.join("objects/info/alternates").exists());

    let reader = cache.join("reader.git");
    git_command_output(
        Command::new("git").args(["init", "--bare"]).arg(&reader),
        None,
    )
    .unwrap();
    fs::write(
        reader.join("objects/info/alternates"),
        format!("{}\n", source.join("objects").display()),
    )
    .unwrap();
    git_command_output(
        Command::new("git").arg("--git-dir").arg(&reader).args([
            "update-ref",
            "refs/heads/main",
            &native_oid,
        ]),
        None,
    )
    .unwrap();
    assert!(git_object_exists(&reader, &secret_blob_oid));

    let budgets = crate::runtime_budgets::RuntimeBudgets::from_config(Default::default());
    let request = |oid: &str| {
        let want = format!("want {oid}\n");
        format!("{:04x}{want}00000009done\n", want.len() + 4).into_bytes()
    };
    for hidden_oid in [&secret_blob_oid, &canonical_merge_oid] {
        let error = crate::git::upload::git_upload_pack_response(
            engine.lease_derived(reader.clone()).unwrap(),
            &request(hidden_oid),
            crate::git::upload::GitProtocol::V0,
            budgets.git_transfer_limits(),
            budgets.admit_upload_pack().await.unwrap(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
    }
    let want = format!("want {native_oid}\n");
    let shallow = format!("shallow {private_oid}\n");
    let deepen = "deepen 2147483647\n";
    let shallow_request = format!(
        "{:04x}{want}{:04x}{shallow}{:04x}{deepen}00000009done\n",
        want.len() + 4,
        shallow.len() + 4,
        deepen.len() + 4,
    );
    let error = crate::git::upload::git_upload_pack_response(
        engine.lease_derived(reader.clone()).unwrap(),
        shallow_request.as_bytes(),
        crate::git::upload::GitProtocol::V0,
        budgets.git_transfer_limits(),
        budgets.admit_upload_pack().await.unwrap(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
    let have_request = |oid: &str| {
        let want = format!("want {native_oid} thin-pack\n");
        let deepen = "deepen 1\n";
        let have = format!("have {oid}\n");
        format!(
            "{:04x}{want}{:04x}{deepen}0000{:04x}{have}0009done\n",
            want.len() + 4,
            deepen.len() + 4,
            have.len() + 4,
        )
        .into_bytes()
    };
    let hidden_have_response = crate::git::upload::git_upload_pack_response(
        engine.lease_derived(reader.clone()).unwrap(),
        &have_request(&private_oid),
        crate::git::upload::GitProtocol::V0,
        budgets.git_transfer_limits(),
        budgets.admit_upload_pack().await.unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(hidden_have_response.status(), axum::http::StatusCode::OK);
    let hidden_have_body = axum::body::to_bytes(hidden_have_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let unknown_have = have_request("0000000000000000000000000000000000000000");
    let response = crate::git::upload::git_upload_pack_response(
        engine.lease_derived(reader.clone()).unwrap(),
        &unknown_have,
        crate::git::upload::GitProtocol::V0,
        budgets.git_transfer_limits(),
        budgets.admit_upload_pack().await.unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(body.windows(4).any(|bytes| bytes == b"PACK"));
    assert_eq!(hidden_have_body, body);
    let response = crate::git::upload::git_upload_pack_response(
        engine.lease_derived(reader.clone()).unwrap(),
        &request(&native_oid),
        crate::git::upload::GitProtocol::V0,
        budgets.git_transfer_limits(),
        budgets.admit_upload_pack().await.unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(body.windows(4).any(|bytes| bytes == b"PACK"));

    let mut extended = projection.clone();
    extended.commits.push(ProjectedCommit {
        projected_id: "after-native".into(),
        logical_commit_id: "after-native".into(),
        visibility_change_set_id: None,
        parent_projected_id: Some(native_oid.clone()),
        author: None,
        message: "after native".into(),
        changes: vec![projected_change("/request.txt", "after native\n")],
        materialization: ProjectionMaterialization::Generate,
    });
    let prefix = cached_projection_prefix(
        &engine,
        &incarnation,
        &labels(&extended),
        &IdentifiedProjection::of(&extended).unwrap(),
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(prefix.commits, projection.commits.len());
    let extended_repo = projection_bare_repo_with_loader(
        &cache,
        &incarnation,
        &labels(&extended),
        &IdentifiedProjection::of(&extended).unwrap(),
        None,
        Some(prefix),
        |blob| Ok(blob.sha256.as_bytes().to_vec()),
    )
    .unwrap();
    assert_eq!(
        git_object_field(&extended_repo, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&extended).unwrap().unwrap()
    );
    assert!(!git_object_exists(&extended_repo, &private_oid));

    for (claimed_parent_oids, rejection) in [
        (
            vec![base_oid.clone(), private_oid.clone()],
            "reaches a parent outside public history",
        ),
        (vec![base_oid.clone()], "parents do not match"),
    ] {
        let mut side_parent = projection.clone();
        side_parent.commits[1]
            .projected_id
            .clone_from(&side_parent_oid);
        side_parent.commits[1].materialization = ProjectionMaterialization::PreserveGitCommit {
            oid: side_parent_oid.clone(),
            parent_oids: claimed_parent_oids,
            tree_oid: native_tree.clone(),
        };
        let error = projection_bare_repo_with_loader(
            &cache,
            &RepositoryIncarnation::new("repo", "repoi_side_parent").unwrap(),
            &labels(&side_parent),
            &IdentifiedProjection::of(&side_parent).unwrap(),
            Some(&source),
            None,
            |blob| Ok(blob.sha256.as_bytes().to_vec()),
        )
        .unwrap_err();
        assert!(error.operator_diagnostic().contains(rejection));
    }
    for entry in fs::read_dir(&cache).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && path != reader {
            for hidden_oid in [&private_oid, &secret_blob_oid] {
                assert!(!git_object_exists(&path, hidden_oid));
            }
        }
    }

    let mut corrupted = projection;
    let ProjectionMaterialization::PreserveGitCommit { tree_oid, .. } =
        &mut corrupted.commits[1].materialization
    else {
        panic!("expected preserved commit")
    };
    *tree_oid = "0000000000000000000000000000000000000000".to_string();
    let Err(error) = IdentifiedProjection::of(&corrupted) else {
        panic!("a corrupted preserved tree must not receive a projection identity");
    };
    assert!(error.operator_diagnostic().contains("tree does not match"));
    assert_eq!(error.public_message(), "Scope hit an internal error.");

    crate::git::storage::remove_dir_if_exists(&root).unwrap();
}

fn merge_commit(repo: &FsPath, tree: &str, parents: [&String; 2]) -> String {
    let [first, second] = parents;
    let oid = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo)
            .args(["commit-tree", tree, "-p", first, "-p", second])
            .env("GIT_AUTHOR_NAME", "Scope")
            .env("GIT_AUTHOR_EMAIL", "scope@scope.local")
            .env("GIT_COMMITTER_NAME", "Scope")
            .env("GIT_COMMITTER_EMAIL", "scope@scope.local")
            .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z"),
        Some(b"merge\n"),
    )
    .unwrap();
    String::from_utf8(oid).unwrap().trim().to_string()
}

fn projected_change(path: &str, content: &str) -> ProjectedChange {
    let mut git_blob = Sha1::new();
    git_blob.update(format!("blob {}\0", content.len()).as_bytes());
    git_blob.update(content.as_bytes());
    ProjectedChange {
        path: ScopePath::parse(path).unwrap(),
        new_content: Some(SourceBlob {
            content_ref: ContentRef::blob_sha256(content),
            sha256: content.to_string(),
            git_oid: hex::encode(git_blob.finalize()),
            git_file_mode: "100644".to_string(),
            size_bytes: content.len() as u64,
        }),
        label: ZoneId::parse("public").unwrap(),
    }
}

#[test]
fn projection_cache_key_uses_labels_and_logical_history() {
    let first = Projection {
        repo_id: "repo".into(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![ProjectedCommit {
            projected_id: "pv_public_logical_1".into(),
            logical_commit_id: "logical".into(),
            visibility_change_set_id: None,
            parent_projected_id: Some("pv_public_parent_0".into()),
            author: None,
            message: "message".into(),
            changes: vec![projected_change("/file", "content")],
            materialization: ProjectionMaterialization::Generate,
        }],
    };
    let mut second = first.clone();
    second.view_key = ViewId::parse("private").unwrap();
    second.commits[0].projected_id = "pv_private_logical_1".into();
    second.commits[0].parent_projected_id = Some("pv_private_parent_0".into());

    assert_eq!(
        projection_cache_keys(
            &test_incarnation(),
            &first,
            &[ZoneId::parse("public").unwrap()]
        )
        .unwrap(),
        projection_cache_keys(
            &test_incarnation(),
            &second,
            &[ZoneId::parse("public").unwrap()]
        )
        .unwrap()
    );
    assert_ne!(
        projection_cache_keys(&test_incarnation(), &first, &labels(&first))
            .unwrap()
            .latest,
        projection_cache_keys(&test_incarnation(), &second, &labels(&second))
            .unwrap()
            .latest
    );
    let keys = projection_cache_keys(&test_incarnation(), &second, &labels(&second)).unwrap();
    assert_eq!(keys.by_commit_count.last(), Some(&keys.latest));
}

#[test]
fn git_backed_projection_copies_only_its_own_blob_without_loading_it() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.git");
    let cache = root.path().join("cache");
    fs::create_dir_all(&cache).unwrap();
    git_command_output(
        Command::new("git").args(["init", "--bare"]).arg(&source),
        None,
    )
    .unwrap();
    let mut change = projected_change("/file", "content");
    let blob = change.new_content.as_mut().unwrap();
    blob.content_ref = ContentRef::git_blob(blob.git_oid.clone());
    let bytes = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(&source)
            .args(["hash-object", "-w", "--stdin"]),
        Some(b"content"),
    )
    .unwrap();
    assert_eq!(String::from_utf8(bytes).unwrap().trim(), blob.git_oid);
    let hidden = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(&source)
            .args(["hash-object", "-w", "--stdin"]),
        Some(b"hidden"),
    )
    .unwrap();
    let hidden = String::from_utf8(hidden).unwrap().trim().to_string();
    let projection = Projection {
        repo_id: "repo".into(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![ProjectedCommit {
            projected_id: "view-logical-1".into(),
            logical_commit_id: "logical".into(),
            visibility_change_set_id: None,
            parent_projected_id: None,
            author: None,
            message: "message".into(),
            changes: vec![change],
            materialization: ProjectionMaterialization::Generate,
        }],
    };
    let repo = projection_bare_repo_with_loader(
        &cache,
        &test_incarnation(),
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        Some(&source),
        None,
        |_| panic!("Git-backed blob must be copied from the source repository"),
    )
    .unwrap();
    let oid = &projection.commits[0].changes[0]
        .new_content
        .as_ref()
        .unwrap()
        .git_oid;
    assert!(git_object_exists(&repo, oid));
    assert!(!repo.join("objects/info/alternates").exists());
    assert_eq!(
        git_object_field(&repo, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&projection)
            .unwrap()
            .unwrap()
    );

    assert!(!git_object_exists(&repo, &hidden));
}

fn projection_tree_path(path: &str) -> GitTreePath {
    GitTreePath::from_scope_path(&ScopePath::parse(path).unwrap()).unwrap()
}

fn git_object_exists(repo: &FsPath, oid: &str) -> bool {
    crate::git::command::git_process_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo)
            .arg("cat-file")
            .arg("-e")
            .arg(format!("{oid}^{{object}}")),
        None,
        scope_git_process::ProcessLimits::new(RuntimeBudgets::default_git_command_timeout()),
    )
    .unwrap()
    .status
    .success()
}

#[test]
fn generated_projection_reuses_only_a_matching_history_prefix() {
    use crate::git::repository_engine::RepositoryEngine;
    use std::cell::Cell;
    let root = tempfile::tempdir().unwrap();
    let engine = RepositoryEngine::for_tests(root.path().to_path_buf(), 100 * 1024 * 1024).unwrap();
    let incarnation = RepositoryIncarnation::new("owner/repo", "repoi_original").unwrap();
    let mut projection = Projection {
        repo_id: "owner/repo".into(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![ProjectedCommit {
            projected_id: "initial".into(),
            logical_commit_id: "initial".into(),
            visibility_change_set_id: None,
            parent_projected_id: None,
            author: None,
            message: "initial".into(),
            changes: (0..40)
                .map(|i| projected_change(&format!("/file-{i}.txt"), &format!("initial {i}\n")))
                .collect(),
            materialization: ProjectionMaterialization::Generate,
        }],
    };
    for i in 1..20 {
        projection.commits.push(ProjectedCommit {
            projected_id: format!("commit-{i}"),
            logical_commit_id: format!("commit-{i}"),
            visibility_change_set_id: None,
            parent_projected_id: Some(projection.commits.last().unwrap().projected_id.clone()),
            author: None,
            message: format!("edit {i}"),
            changes: vec![projected_change("/file-0.txt", &format!("edit {i}\n"))],
            materialization: ProjectionMaterialization::Generate,
        });
    }
    let loaded = Cell::new(0);
    let bytes = Cell::new(0);
    let loader = |blob: &SourceBlob| {
        loaded.set(loaded.get() + 1);
        bytes.set(bytes.get() + blob.sha256.len());
        Ok(blob.sha256.as_bytes().to_vec())
    };
    let cold_started = std::time::Instant::now();
    let base = projection_bare_repo_with_loader(
        root.path(),
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
        None,
        loader,
    )
    .unwrap();
    let cold_elapsed = cold_started.elapsed();
    assert_eq!(
        loaded.get(),
        59,
        "only changed blobs are loaded, not every file at every commit"
    );
    let cold_bytes = bytes.get();
    assert_eq!(
        git_object_field(&base, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&projection)
            .unwrap()
            .unwrap()
    );

    projection.commits.push(ProjectedCommit {
        projected_id: "append".into(),
        logical_commit_id: "append".into(),
        visibility_change_set_id: None,
        parent_projected_id: Some("commit-19".into()),
        author: None,
        message: "append".into(),
        changes: vec![projected_change("/file-0.txt", "appended\n")],
        materialization: ProjectionMaterialization::Generate,
    });
    let prefix = cached_projection_prefix(
        &engine,
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(prefix.commits, 20);
    loaded.set(0);
    bytes.set(0);
    let warm_started = std::time::Instant::now();
    let appended = projection_bare_repo_with_loader(
        root.path(),
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
        Some(prefix),
        loader,
    )
    .unwrap();
    let warm_elapsed = warm_started.elapsed();
    assert_eq!(loaded.get(), 1);
    assert_eq!(
        git_object_field(&appended, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&projection)
            .unwrap()
            .unwrap()
    );
    assert!(
        !appended.join("objects/info/alternates").exists(),
        "prefix can be evicted independently"
    );
    fs::remove_dir_all(&base).unwrap();
    git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(&appended)
            .args(["fsck", "--no-dangling"]),
        None,
    )
    .unwrap();
    eprintln!(
        "projection proof: cold={} blobs / {} bytes / {:?}; append={} blob / {} bytes / {:?}; base={}; append={}",
        59,
        cold_bytes,
        cold_elapsed,
        loaded.get(),
        bytes.get(),
        warm_elapsed,
        base.display(),
        appended.display()
    );

    let mut mode_change = projected_change("/file-0.txt", "appended\n");
    mode_change.new_content.as_mut().unwrap().git_file_mode = "100755".into();
    projection.commits.push(ProjectedCommit {
        projected_id: "mode".into(),
        logical_commit_id: "mode".into(),
        visibility_change_set_id: None,
        parent_projected_id: Some("append".into()),
        author: None,
        message: "mode only".into(),
        changes: vec![mode_change],
        materialization: ProjectionMaterialization::Generate,
    });
    let prefix = cached_projection_prefix(
        &engine,
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(prefix.commits, 21);
    let mode_only = projection_bare_repo_with_loader(
        root.path(),
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
        Some(prefix),
        |_| panic!("mode-only append must reuse the verified blob"),
    )
    .unwrap();
    assert_eq!(
        git_object_field(&mode_only, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&projection)
            .unwrap()
            .unwrap()
    );

    projection.commits[0].changes.remove(1);
    assert!(
        cached_projection_prefix(
            &engine,
            &incarnation,
            &labels(&projection),
            &IdentifiedProjection::of(&projection).unwrap(),
            None
        )
        .unwrap()
        .is_none()
    );
    let rewritten = projection_bare_repo_with_loader(
        root.path(),
        &incarnation,
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
        None,
        loader,
    )
    .unwrap();
    assert_eq!(
        git_object_field(&rewritten, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&projection)
            .unwrap()
            .unwrap()
    );
    let other = RepositoryIncarnation::new("owner/repo", "repoi_recreated").unwrap();
    assert!(
        cached_projection_prefix(
            &engine,
            &other,
            &labels(&projection),
            &IdentifiedProjection::of(&projection).unwrap(),
            None
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn incremental_index_handles_deletes_modes_and_directory_replacement() {
    let root = tempfile::tempdir().unwrap();
    let mut executable = projected_change("/bin/run", "#!/bin/sh\n");
    executable.new_content.as_mut().unwrap().git_file_mode = "100755".into();
    let mut link = projected_change("/bin/latest", "run");
    link.new_content.as_mut().unwrap().git_file_mode = "120000".into();
    let changes = vec![
        vec![projected_change("/path", "original"), executable, link],
        vec![
            ProjectedChange {
                path: ScopePath::parse("/path").unwrap(),
                new_content: None,
                label: ZoneId::parse("public").unwrap(),
            },
            projected_change("/path/child", "child"),
        ],
        vec![
            ProjectedChange {
                path: ScopePath::parse("/path/child").unwrap(),
                new_content: None,
                label: ZoneId::parse("public").unwrap(),
            },
            projected_change("/path", "replacement"),
        ],
    ];
    let projection = Projection {
        repo_id: "repo".into(),
        view_key: ViewId::parse("public").unwrap(),
        commits: changes
            .into_iter()
            .enumerate()
            .map(|(i, changes)| ProjectedCommit {
                projected_id: i.to_string(),
                logical_commit_id: i.to_string(),
                visibility_change_set_id: None,
                parent_projected_id: i.checked_sub(1).map(|p| p.to_string()),
                author: None,
                message: i.to_string(),
                changes,
                materialization: ProjectionMaterialization::Generate,
            })
            .collect(),
    };
    let repo = projection_bare_repo_with_loader(
        root.path(),
        &test_incarnation(),
        &labels(&projection),
        &IdentifiedProjection::of(&projection).unwrap(),
        None,
        None,
        |b| Ok(b.sha256.as_bytes().to_vec()),
    )
    .unwrap();
    assert_eq!(
        git_object_field(&repo, "HEAD", "%H").unwrap(),
        scope_git::projection_head_oid(&projection)
            .unwrap()
            .unwrap()
    );
}

fn test_incarnation() -> RepositoryIncarnation {
    RepositoryIncarnation::new("repo", "repoi_projection").unwrap()
}

fn labels(projection: &Projection) -> Vec<ZoneId> {
    view_labels(&Views::builtin(), &projection.view_key)
}

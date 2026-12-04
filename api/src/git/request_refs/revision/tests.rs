use super::*;
use crate::git::command::run_git_output;
use scope_domain::requests::RequestActorRole;
use scope_domain::views::{ViewId, ZoneId};
use std::sync::Arc;

fn fixture() -> (crate::git::test_repo::TestRepo, RequestRevision) {
    let source = crate::git::test_repo::TestRepo::init();
    crate::git::test_repo::pinned_identity_git(&source, &["branch", "-m", "topic"], None);
    fs::write(source.join("file.txt"), "base\n").unwrap();
    source.commit_all("fixture");
    let old_head_oid = source.oid("HEAD");
    fs::write(source.join("file.txt"), "changed\n").unwrap();
    source.commit_all("fixture");
    let new_head_oid = source.oid("HEAD");
    (
        source,
        RequestRevision {
            base_version: 1,
            id: "revision".into(),
            request_id: "request".into(),
            position: 1,
            actor_user_id: Some("owner".into()),
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: old_head_oid.clone(),
            },
            main_ancestor_oid: old_head_oid.clone(),
            rewrote_history: false,
            old_head_oid,
            new_head_oid,
            created_at_unix: 1,
        },
    )
}

fn request_fixture() -> Request {
    Request::restore(scope_domain::requests::StoredRequest {
        id: "request".into(),
        repo_id: "owner/repo".into(),
        author_user_id: Some("owner".into()),
        author_role: RequestActorRole::Owner,
        view: ViewId::parse("private").unwrap(),
        change: Some(scope_domain::requests::RequestChange {
            branch_name: "topic".into(),
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: "a".repeat(40),
            },
            base_version: 1,
            stack_status: scope_domain::requests::RequestStackStatus::Main,
            stack_depth: 1,
            main_ancestor_oid: "a".repeat(40),
            head_oid: "b".repeat(40),
            pushed_at_unix: None,
        }),
        title: "request".into(),
        description_markdown: String::new(),
        ask: None,
        activity_version: 1,
        lifecycle: scope_domain::requests::RequestLifecycle::default(),
        created_at_unix: 1,
        updated_at_unix: 1,
    })
    .unwrap()
}

fn seed_repository(
    state: &AppState,
    revisions: Vec<RequestRevision>,
) -> (RepositoryIncarnation, String) {
    let owner = scope_domain::account::UserAccount {
        id: "owner".into(),
        handle: "owner".into(),
        email: "owner@example.invalid".into(),
        email_verified: true,
    };
    let repo = scope_domain::repository::Repository::new(
        &owner,
        "repo",
        ZoneId::parse("private").unwrap(),
        "repoi_revision",
    )
    .unwrap();
    let incarnation = repo.record.incarnation();
    let generation = repo
        .repo_config
        .object_generation_for_view(repo.repo_config.views.full());
    state
        .metadata
        .admin()
        .seed_catalog_for_tests(scope_postgres::db::CatalogFixture {
            users: std::collections::BTreeMap::from([(owner.id.clone(), owner)]),
            repositories: std::collections::BTreeMap::from([(repo.record.id.clone(), repo)]),
            requests: std::collections::BTreeMap::from([("request".into(), request_fixture())]),
            request_revisions: revisions
                .into_iter()
                .map(|revision| (revision.id.clone(), revision))
                .collect(),
            ..Default::default()
        })
        .unwrap();
    (incarnation, generation)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revision_inspection_jobs_clean_up_and_keep_the_canonical_lease() {
    let (source, revision) = fixture();
    let state = AppState::test_state();
    let (incarnation, generation) = seed_repository(&state, Vec::new());
    let shelf = request_object_repos(&state, &incarnation, &generation, "owner")
        .unwrap()
        .shared;
    run_git(
        Some(&shelf),
        &["fetch", source.to_str().unwrap(), &revision.new_head_oid],
        "prepare pooled revision",
    )
    .unwrap();
    let read = || {
        let state = state.clone();
        let revision = revision.clone();
        let incarnation = incarnation.clone();
        async move {
            with_request_revision_store_repo(
                &state,
                &incarnation,
                &request_fixture(),
                &revision,
                move |repo, revision| {
                    let result = run_git_output(
                        Some(repo),
                        &[
                            "diff",
                            &revision.old_head_oid,
                            &revision.new_head_oid,
                            "--",
                            "file.txt",
                        ],
                        "inspect legacy revision",
                    )?;
                    Ok((repo.to_path_buf(), result))
                },
            )
            .await
            .unwrap()
        }
    };
    let (first, second) = tokio::join!(read(), read());
    for (job, result) in [first, second, read().await] {
        assert!(!job.exists());
        assert!(
            String::from_utf8(result.stdout)
                .unwrap()
                .contains("+changed")
        );
    }
    let error_path = Arc::new(std::sync::Mutex::new(None));
    let captured = error_path.clone();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests("owner/repo", |repo| {
            repo.bump_content_version();
            repo.git_head = Some(scope_domain::repository::git::GitHead::new(
                "f".repeat(40),
                1,
                1,
            ));
        })
        .await
        .unwrap();
    let canonical = state.repository_engine.repository_path(&incarnation);
    super::super::ensure_local_bare_repo(canonical.clone()).unwrap();
    let canonical_for_read = canonical.clone();
    let engine = state.repository_engine.clone();
    let incarnation_for_read = incarnation.clone();
    with_request_revision_store_repo(
        &state,
        &incarnation,
        &request_fixture(),
        &revision,
        move |_, _| {
            if engine
                .delete_repository_cache(&incarnation_for_read)
                .unwrap()
                || !canonical_for_read.exists()
            {
                return Err(ApiError::internal_message(
                    "canonical lease was lost during the read",
                ));
            }
            Ok(())
        },
    )
    .await
    .unwrap();
    let failed: Result<(), ApiError> = with_request_revision_store_repo(
        &state,
        &RepositoryIncarnation::new("owner/repo", "repoi_revision").unwrap(),
        &request_fixture(),
        &revision,
        move |repo, _| {
            *captured.lock().unwrap() = Some(repo.to_path_buf());
            Err(ApiError::bad_request("inspection failed"))
        },
    )
    .await;
    assert!(failed.is_err());
    assert!(!error_path.lock().unwrap().as_ref().unwrap().exists());
}

#[test]
fn startup_removes_abandoned_revision_jobs() {
    let root = tempfile::tempdir().unwrap();
    let abandoned = root.path().join("git-jobs/revision-abandoned");
    fs::create_dir_all(&abandoned).unwrap();
    fs::write(abandoned.join("objects"), "abandoned").unwrap();
    sweep_revision_jobs(root.path()).unwrap();
    assert!(!abandoned.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_view_revision_job_cannot_borrow_authored_shelf_objects() {
    let (source, mut revision) = fixture();
    let hidden = revision.new_head_oid.clone();
    let state = AppState::test_state();
    let (incarnation, generation) = seed_repository(&state, Vec::new());
    let repos = request_object_repos(&state, &incarnation, &generation, "owner").unwrap();
    for (repo, head) in [
        (&repos.shared, &revision.old_head_oid),
        (&repos.authored, &hidden),
    ] {
        run_git(
            Some(repo),
            &["fetch", source.to_str().unwrap(), head],
            "prepare shelf isolation",
        )
        .unwrap();
    }
    revision.new_head_oid = revision.old_head_oid.clone();
    let (readable, leaked) = with_request_revision_store_repo(
        &state,
        &incarnation,
        &request_fixture(),
        &revision,
        move |job, revision| {
            let present = present_commits(
                job,
                [&revision.new_head_oid, &hidden]
                    .into_iter()
                    .map(String::as_str),
            )?;
            Ok((
                present.contains(&revision.new_head_oid),
                present.contains(&hidden),
            ))
        },
    )
    .await
    .unwrap();
    assert!(readable);
    assert!(!leaked, "full-view shared job reached an author's draft");
}

#[test]
fn head_content_needs_every_object_of_the_head_tree() {
    let (source, revision) = fixture();
    assert!(head_content_readable(source.path(), &revision.new_head_oid).unwrap());
    let blob = source.oid(&format!("{}:file.txt", revision.new_head_oid));
    fs::remove_file(
        source
            .join(".git/objects")
            .join(&blob[..2])
            .join(&blob[2..]),
    )
    .unwrap();
    assert!(!head_content_readable(source.path(), &revision.new_head_oid).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_revision_inspections_reuse_a_pooled_blob_reader_on_the_shelf() {
    let (source, revision) = fixture();
    let blob_oid = source.oid(&format!("{}:file.txt", revision.new_head_oid));
    let state = AppState::test_state();
    let (incarnation, generation) = seed_repository(&state, Vec::new());
    let repos = request_object_repos(&state, &incarnation, &generation, "owner").unwrap();
    run_git(
        Some(&repos.shared),
        &[
            "fetch",
            source.to_str().unwrap(),
            &revision.old_head_oid,
            &revision.new_head_oid,
        ],
        "seed shared shelf for pooled blob reuse",
    )
    .unwrap();
    let request = request_fixture();
    let mut observed_pids = Vec::new();
    for _ in 0..2 {
        let inspection_state = state.clone();
        let oid = blob_oid.clone();
        let content = with_request_revision_shelf_repo(
            &state,
            &incarnation,
            &request,
            &revision,
            move |_job, shelf, _rev| {
                crate::use_cases::request_diff_file::request_blob_content(
                    &inspection_state,
                    shelf,
                    &oid,
                )
            },
        )
        .await
        .unwrap();
        assert_eq!(
            content,
            crate::use_cases::request_diff_file::RequestBlobContent::Text("changed\n".to_string())
        );
        observed_pids.push(state.repository_engine.blob_readers().idle_pids());
    }
    assert_eq!(observed_pids[0].len(), 1);
    assert_eq!(observed_pids[0], observed_pids[1]);
}

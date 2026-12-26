use super::{
    policy::assert_public_reads_hide,
    slabs::{frame, large, sorted},
    *,
};

use serde_json::json;
use std::collections::BTreeSet;

const REQUESTS: &str = "/v1/repos/owner/repo/visibility-requests";
const CONFIG: &str = "/v1/repos/owner/repo/config";

#[tokio::test]
async fn visibility_requires_fresh_review_and_separate_authority() {
    let native = native_with(RepoLifecycleState::AwaitingFirstPush).await;
    let writer = add_test_member(
        &native.state,
        ("visibility-writer", "writer", "writer@example.com"),
        member_permissions(true, false),
    )
    .await;
    let app = &native.app;
    native
        .sql("UPDATE scope_repositories SET repo_config = repo_config - 'history'")
        .await;
    let config = app.get(CONFIG, &owner()).ok().await;
    let mut proposal = json!({
        "config_hash": config["config_hash"], "reason": "Keep unmatched files private",
        "files": config["config"]["files"],
    });
    app.post(REQUESTS, &owner(), &proposal)
        .expect_status(StatusCode::BAD_REQUEST)
        .await;
    proposal["files"]["default"] = json!("private");
    let initial = app.post(REQUESTS, &owner(), &proposal).ok().await;
    let decision = |request: &serde_json::Value| {
        format!("{REQUESTS}/{}/decision", request["id"].as_str().unwrap())
    };
    let approve = json!({"approve": true});
    app.post(decision(&initial), &owner(), &approve).ok().await;
    app.post(REQUESTS, &owner(), &proposal)
        .expect_status(StatusCode::CONFLICT)
        .await;
    native
        .push_files("private", &owner(), &[("/new.txt", b"restricted")])
        .await;
    let updated = app.get(CONFIG, &owner()).ok().await;
    proposal["config_hash"] = updated["config_hash"].clone();
    proposal["files"]["default"] = json!("public");
    proposal["reason"] = json!("Publish unmatched files");
    let preview = app
        .post(format!("{REQUESTS}/preview"), &owner(), &proposal)
        .ok()
        .await;
    let publish = format!(
        "{REQUESTS}?expected_preview={}",
        preview["preview_id"].as_str().unwrap()
    );
    app.post(&publish, &writer, &proposal)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    let request = app.post(REQUESTS, &writer, &proposal).ok().await;
    assert_eq!(request["changes"][0]["gained"], json!(["Public"]));
    let uri = decision(&request);
    app.post(&uri, &writer, &approve)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    app.get(REQUESTS, &member())
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    native
        .push_files("private", &owner(), &[("/unreviewed.txt", b"also private")])
        .await;
    app.post(&publish, &owner(), &proposal)
        .expect_status(StatusCode::CONFLICT)
        .await;
    app.post(&uri, &owner(), &approve)
        .expect_status(StatusCode::CONFLICT)
        .await;
    let declined = app
        .post(&uri, &owner(), json!({"approve": false}))
        .ok()
        .await;
    assert_eq!(declined["status"], "declined");
    native.sql(
        "INSERT INTO scope_visibility_requests (id, incarnation_id, base_version, proposal, created_at_unix)
         SELECT 'older_' || n, incarnation_id, base_version, proposal, 0
         FROM (SELECT * FROM scope_visibility_requests LIMIT 1) seed CROSS JOIN generate_series(1, 49) n"
    ).await;
    let page = app.get(REQUESTS, &owner()).ok().await;
    let rows = page["requests"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    assert!(rows[0].get("changes").is_none());
    assert_eq!(page["next_before"], rows[49]["id"]);
    let cursor = page["next_before"].as_str().unwrap();
    let last = app
        .get(format!("{REQUESTS}?before={cursor}"), &owner())
        .ok()
        .await;
    assert_eq!(last["requests"].as_array().unwrap().len(), 1);
    assert_ne!(last["requests"][0]["id"], cursor);
    assert!(last["next_before"].is_null());
    app.post(&uri, &owner(), &approve)
        .expect_status(StatusCode::CONFLICT)
        .await;
    assert_eq!(
        app.get(CONFIG, &owner()).ok().await["config_hash"],
        updated["config_hash"]
    );
}

#[tokio::test]
async fn native_vcs_rebuild_moves_reclassified_paths_into_their_new_zone() {
    let native = native().await;
    let readme = b"# readme\n".to_vec();
    let secret = b"was public, now private\n".to_vec();
    let big = large(300 * 1024, 7);
    native
        .push_files(
            "private",
            &owner(),
            &[
                ("/README.md", &readme),
                ("/docs/secret.txt", &secret),
                ("/docs/old.txt", b"retired"),
            ],
        )
        .await;
    native
        .push(
            "private",
            &owner(),
            &[
                upsert("/docs/big.bin", &big),
                DeltaOp::Delete {
                    path: ScopePath::parse("/docs/old.txt").unwrap(),
                },
            ],
            vec![upload(&big)],
        )
        .await;
    let draft = large(300 * 1024, 13);
    let other = native
        .start_request_id(&owner(), "unrelated", "private")
        .await;
    native
        .revise_files(
            ("private", &owner()),
            &other,
            &[
                ("/other.txt", b"unrelated"),
                ("/secret/duplicate.bin", &big),
                ("/secret/draft.bin", &draft),
            ],
        )
        .await;
    native.changes(&owner(), &other, "").await;
    let before = native.sync("public", &member(), true).await;
    assert!(before.objects.iter().any(|object| object.bytes == secret));
    let slab_id = before.published_slabs[0].slab_id.clone();
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(&big)])
            .await,
        [frame(&big)]
    );

    let app = &native.app;
    let cli = cli_bearer(app).await;
    let config = app.get(CONFIG, &cli).ok().await;
    let proposal = json!({
        "config_hash": config["config_hash"], "reason": "Restrict internal docs",
        "files": { "default": "public", "rules": [
            {"path": "/secret/**", "zone": "private"},
            {"path": "/docs/**", "zone": "private"}
        ] }
    });
    let preview = app
        .post(format!("{REQUESTS}/preview"), &cli, &proposal)
        .ok()
        .await;
    assert_eq!(preview["can_publish"], true);
    assert_eq!(app.get(REQUESTS, &cli).ok().await["requests"], json!([]));
    let publish = format!(
        "{REQUESTS}?expected_preview={}",
        preview["preview_id"].as_str().unwrap()
    );
    let mut different = proposal.clone();
    different["files"]["default"] = json!("private");
    app.post(&publish, &cli, &different)
        .expect_status(StatusCode::CONFLICT)
        .await;
    let request = app.post(&publish, &cli, &proposal).ok().await;
    assert_eq!(request["changes"], preview["changes"]);
    let changes = request["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    for change in changes {
        if change["path"] == "/docs/old.txt" {
            assert_eq!(change["history_only"], true);
            assert_eq!(change["lost"], json!([]));
        } else {
            assert_eq!(change["lost"], json!(["Public"]));
        }
    }
    assert_eq!(
        app.post(REQUESTS, &cli, &proposal).ok().await["id"],
        request["id"]
    );
    let id = request["id"].as_str().unwrap();
    let uri = format!("{REQUESTS}/{id}/decision");
    let approve = json!({"approve": true});

    assert_eq!(
        native.sync("public", &member(), false).await.frontier,
        before.frontier
    );
    native
        .sql("ALTER TABLE scope_vcs_zone_frontiers ADD CONSTRAINT interrupt_rebuild CHECK (false) NOT VALID")
        .await;
    app.post(&uri, &owner(), &approve)
        .expect_status(StatusCode::INTERNAL_SERVER_ERROR)
        .await;
    native
        .sql("ALTER TABLE scope_vcs_zone_frontiers DROP CONSTRAINT interrupt_rebuild")
        .await;
    assert_eq!(
        app.get(CONFIG, &owner()).ok().await["config_hash"],
        config["config_hash"]
    );
    assert_eq!(
        app.get(format!("{REQUESTS}?id={id}"), &owner()).ok().await["detail"],
        request
    );
    assert_eq!(
        native.sync("public", &member(), true).await.frontier,
        before.frontier
    );
    let approved = app.post(&uri, &cli, &approve).ok().await;
    assert_eq!(approved["status"], "approved");
    assert!(approved["decided_by"].is_string());
    assert_eq!(app.post(&uri, &owner(), &approve).ok().await, approved);
    assert_eq!(
        app.get(format!("{REQUESTS}?id={id}"), &owner()).ok().await["detail"],
        approved
    );
    let (status, body) = native
        .json(
            "GET",
            &requests::request_uri(&other, "/changes"),
            &owner(),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_public_reads_hide(&native, "/docs/secret.txt", &secret, Some(&slab_id)).await;
    assert_public_reads_hide(&native, "/docs/big.bin", &big, Some(&slab_id)).await;

    let full = native.open("private", &owner()).await;
    assert_eq!(manifest_paths(&full, "public"), ["/README.md"]);
    assert_eq!(
        manifest_paths(&full, "private"),
        ["/docs/big.bin", "/docs/secret.txt"]
    );
    let moved = native
        .objects("private", &owner(), vec![blob_id(&secret), blob_id(&big)])
        .await;
    assert_eq!(sorted(moved), sorted(vec![frame(&secret), frame(&big)]));
    let full_open: OpenResponse = native
        .ok("open", "private", &owner(), &OpenRequest::head(true))
        .await;
    let mut served = Vec::new();
    for slab in full_open
        .published_slabs
        .iter()
        .filter(|slab| slab.zone == zone("private"))
    {
        let objects = native
            .slab_objects("private", &owner(), "private", &slab.slab_id)
            .await;
        assert!(!objects.is_empty());
        served.extend(objects.into_iter().map(|(id, _)| id));
    }
    assert!(served.contains(&blob_id(&big)));
    assert!(!served.contains(&blob_id(&draft)));

    let mut stale = SyncRequest {
        snapshot_id: None,
        checkout: Some(scope_vcs::SyncCheckout {
            incarnation_id: before.incarnation_id.clone().unwrap(),
            policy_digest: before.policy_digest.clone().unwrap(),
            frontier: before.frontier.clone(),
        }),
        ref_name: "main".into(),
        frontier: before.frontier.clone(),
        include_objects: true,
    };
    let (status, body) = native.post("sync", "public", Some(&member()), &stale).await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("was rebuilt"), "{text}");
    assert!(!text.contains("now private"), "{text}");

    stale.checkout.as_mut().unwrap().policy_digest = full.policy_digest.unwrap();
    assert_eq!(
        native
            .post("sync", "public", Some(&member()), &stale)
            .await
            .0,
        StatusCode::CONFLICT
    );

    let (status, body) = native
        .post(
            "prepare",
            "public",
            Some(&member()),
            &PrepareRequest {
                expected_zone_seqs: before.frontier.clone(),
                ops: vec![upsert("/README.md", b"stale prepare\n")],
                expected_incarnation_id: None,
            },
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let public_history: OpenResponse = native
        .ok("open", "public", &member(), &OpenRequest::head(true))
        .await;
    assert!(
        public_history
            .published_slabs
            .iter()
            .all(|slab| slab.slab_id != slab_id)
    );

    let rebuilt = native.frontier().await;
    native.open("public", &member()).await;
    assert_eq!(native.frontier().await, rebuilt);

    let edited = b"still private\n".to_vec();
    let applied = native
        .push_files("private", &owner(), &[("/docs/secret.txt", &edited)])
        .await;
    assert_eq!(
        applied.committed_zones.keys().collect::<Vec<_>>(),
        [&zone("private")]
    );
    let merged_readme = b"# readme, merged\n".to_vec();
    let pushed = native
        .push_files("public", &member(), &[("/README.md", &merged_readme)])
        .await;
    assert_eq!(
        pushed.committed_zones.keys().collect::<Vec<_>>(),
        [&zone("public")]
    );
    let synced: SyncResponse = native
        .ok(
            "sync",
            "public",
            &member(),
            &SyncRequest {
                snapshot_id: None,
                checkout: None,
                ref_name: "main".into(),
                frontier: BTreeMap::from([(zone("public"), rebuilt[&zone("public")])]),
                include_objects: true,
            },
        )
        .await;
    assert!(
        synced
            .objects
            .iter()
            .any(|object| object.bytes == merged_readme)
    );
}

#[tokio::test]
async fn visibility_preview_lists_exactly_the_files_that_change_zone() {
    let native = native().await;
    let paths = [
        "/README.md",
        "/a!",
        "/a/b",
        "/a-b/c",
        "/docs/guide.md",
        "/Docs/Guide.md",
        "/docs/deep/er/x",
        "/docs2/x",
        "/caf\u{e9}/menu",
        "/cafe\u{301}/bill",
        "/stra\u{df}e",
        "/secret/key",
        "/secret/open/x",
        "/removed/file",
    ];
    let files = paths.map(|path| (path, path.as_bytes()));
    native.push_files("private", &owner(), &files).await;
    let removed = DeltaOp::Delete {
        path: ScopePath::parse("/removed/file").unwrap(),
    };
    native.push("private", &owner(), &[removed], vec![]).await;

    let current = native_config();
    let config = native.app.get(CONFIG, &owner()).ok().await;
    let patterns = paths
        .iter()
        .flat_map(|path| {
            let folder = &path[..path.rfind('/').unwrap()];
            [
                path.to_string(),
                path.to_uppercase(),
                format!("{path}/**"),
                format!("{folder}/**"),
                format!("{}/**", folder.to_uppercase()),
            ]
        })
        .filter(|pattern| pattern != "/**")
        .collect::<Vec<_>>();
    let mut seed = 0x5c09_e7c5_u64;
    let mut below = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % limit as u64) as usize
    };
    for _ in 0..60 {
        let mut candidate = current.clone();
        candidate.files.default = zone(["public", "private"][below(2)]);
        candidate.files.rules = (0..below(6))
            .map(|_| RepoConfigFileRule {
                path: patterns[below(patterns.len())].clone(),
                zone: zone(["public", "private"][below(2)]),
            })
            .collect();
        if candidate.files == current.files {
            continue;
        }
        let expected = paths
            .iter()
            .filter_map(|path| {
                let parsed = ScopePath::parse(path).unwrap();
                let before = current.label_for_path(&parsed).to_string();
                let after = candidate.label_for_path(&parsed).to_string();
                let history_only = *path == "/removed/file";
                (before != after).then(|| (path.to_string(), before, after, history_only))
            })
            .collect::<BTreeSet<_>>();
        let proposal = json!({
            "config_hash": config["config_hash"],
            "reason": "Compare zones",
            "files": candidate.files,
        });
        let preview = native
            .app
            .post(format!("{REQUESTS}/preview"), &owner(), &proposal)
            .ok()
            .await;
        let listed = preview["changes"].as_array().unwrap();
        let actual = listed
            .iter()
            .map(|change| {
                let text = |field: &str| change[field].as_str().unwrap().to_string();
                (
                    text("path"),
                    text("before_zone"),
                    text("after_zone"),
                    change["history_only"].as_bool().unwrap(),
                )
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(listed.len(), actual.len());
        assert_eq!(actual, expected, "{:?}", candidate.files);
    }
}

#[tokio::test]
async fn independent_visibility_review_follows_the_identity_across_clients() {
    let native = native().await;
    let app = &native.app;
    let reviewer = add_test_member(
        &native.state,
        ("reviewer", "reviewer", "reviewer@example.com"),
        member_permissions(true, true),
    )
    .await;
    let cli = cli_bearer(app).await;
    let policy = "/v1/repos/owner/repo/visibility-policy";
    let independent = json!({"require_independent_review":true});
    let direct = json!({"require_independent_review":false});
    assert_eq!(app.get(policy, &cli).ok().await, direct);
    app.put(policy, &reviewer, &independent)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    let config = app.get(CONFIG, &cli).ok().await;
    let proposal = json!({"config_hash":config["config_hash"], "reason":"Make new files private",
        "files":{"default":"private"}});
    let before = app.post(REQUESTS, &cli, &proposal).ok().await;
    assert_eq!(app.put(policy, &cli, &independent).ok().await, independent);
    let preview = app
        .post(format!("{REQUESTS}/preview"), &cli, &proposal)
        .ok()
        .await;
    assert_eq!(preview["can_publish"], false);
    app.post(
        format!(
            "{REQUESTS}?expected_preview={}",
            preview["preview_id"].as_str().unwrap()
        ),
        &cli,
        &proposal,
    )
    .expect_status(StatusCode::FORBIDDEN)
    .await;
    let decision =
        |r: &serde_json::Value| format!("{REQUESTS}/{}/decision", r["id"].as_str().unwrap());
    let approve = json!({"approve":true});
    app.post(decision(&before), &reviewer, &approve)
        .expect_status(StatusCode::CONFLICT)
        .await;
    let pending = app.post(REQUESTS, &cli, &proposal).ok().await;
    assert_eq!(pending["needs_another_reviewer"], true);
    let uri = decision(&pending);
    app.post(&uri, &owner(), &approve)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    app.post(&uri, &cli, &approve)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    app.put(policy, &reviewer, &direct)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    assert_eq!(
        app.get(CONFIG, &cli).ok().await["config_hash"],
        config["config_hash"]
    );
    let approved = app.post(&uri, &reviewer, &approve).ok().await;
    assert_eq!(approved["decided_by"], "reviewer");
    let id = pending["id"].as_str().unwrap();
    assert_eq!(
        app.get(format!("{REQUESTS}?id={id}"), &cli).ok().await["detail"],
        approved
    );
    assert_eq!(
        app.get(CONFIG, &cli).ok().await["config"]["files"]["default"],
        "private"
    );
    assert_eq!(app.put(policy, &owner(), &direct).ok().await, direct);
}

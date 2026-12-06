use super::*;
use serde_json::{Value, json};

impl Native {
    async fn set_rules(&self, rules: &[(&str, &str)]) {
        let rules = rules
            .iter()
            .map(|(path, zone_name)| RepoConfigFileRule {
                path: (*path).to_string(),
                zone: zone(zone_name),
            })
            .collect::<Vec<_>>();
        self.state
            .metadata
            .repositories()
            .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
                repo.repo_config.files.rules = rules;
                repo.repo_config.validate().unwrap();
                repo.bump_content_version();
            })
            .await
            .unwrap();
    }

    async fn frontier(&self) -> BTreeMap<ZoneId, u64> {
        self.sync("private", &owner(), false).await.frontier
    }
}

fn smuggled_upsert(path: &str) -> Value {
    json!({
        "op": "upsert",
        "path": path,
        "mode": FileMode::Regular,
        "object_id": blob_id(b"escape"),
        "size_bytes": 6,
    })
}

#[tokio::test]
async fn native_vcs_rejects_noncanonical_paths_before_policy_or_persistence() {
    let native = native().await;
    let seed = b"seed\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", &seed)],
            vec![upload(&seed)],
        )
        .await;
    let before = native.frontier().await;
    let ticket = native
        .prepare("private", &owner(), &[upsert("/ok.txt", b"escape")])
        .await;
    let upload = serde_json::to_value(vec![upload(b"escape")]).unwrap();
    for raw in [
        "/../outside.txt",
        "outside.txt",
        "/a//b",
        "/a/./b",
        "/",
        "/.git/config",
        "/vendor/.GIT/HEAD",
        "/vendor/.g\u{200c}it/config",
        "/vendor/git~1/config",
    ] {
        let ops = json!([smuggled_upsert(raw)]);
        let requests = [
            (
                "prepare",
                json!({
                    "base_change_id": null,
                    "expected_zone_seqs": {},
                    "ops": ops,
                    "candidate_objects": [],
                }),
            ),
            (
                "apply",
                json!({
                    "ticket_id": ticket.ticket_id,
                    "message": "escape",
                    "ops": ops,
                    "uploaded_objects": upload,
                    "mode": {"kind": "main"},
                }),
            ),
            (
                "merge",
                json!({
                    "base_change_id": null,
                    "base_zone_seqs": {"public": 1},
                    "request_ops": ops,
                    "uploaded_objects": upload,
                    "message": "escape",
                    "allow_conflicts": false,
                }),
            ),
        ];
        for (action, body) in requests {
            let (status, response) = native.post(action, "private", Some(&owner()), &body).await;
            let text = String::from_utf8_lossy(&response);
            assert_eq!(status, StatusCode::BAD_REQUEST, "{action} {raw}: {text}");
            assert!(
                text.contains("not a canonical repository file path"),
                "{action} {raw}: {text}"
            );
        }
    }
    assert_eq!(native.frontier().await, before);
}

#[tokio::test]
async fn native_vcs_reads_fail_closed_after_a_path_is_reclassified_private() {
    let native = native().await;
    let secret = b"was public, now private\n".to_vec();
    let big = (0..300 * 1024)
        .map(|index| (index as u8).wrapping_mul(13).wrapping_add(5))
        .collect::<Vec<u8>>();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/secret.txt", &secret)],
            vec![upload(&secret)],
        )
        .await;
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/big.bin", &big)],
            vec![upload(&big)],
        )
        .await;
    let synced = native.sync("public", &member(), true).await;
    assert!(synced.objects.iter().any(|object| object.bytes == secret));
    let slab_id = synced.published_slabs[0].slab_id.clone();

    native
        .set_rules(&[
            ("/secret/**", "private"),
            ("/docs/secret.txt", "private"),
            ("/docs/big.bin", "private"),
        ])
        .await;
    let open = OpenRequest {
        ref_name: "main".into(),
        include_history: true,
    };
    let sync = SyncRequest {
        ref_name: "main".into(),
        frontier: BTreeMap::new(),
        include_objects: true,
    };
    let opened = native.post("open", "public", Some(&member()), &open).await;
    let synced = native.post("sync", "public", Some(&member()), &sync).await;
    let uri = routes::vcs_slab(
        "public",
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        "public",
        &slab_id,
    );
    let slab = native.call("GET", &uri, Some(&member()), None).await;
    for (name, (status, body)) in [("open", opened), ("sync", synced), ("slab", slab)] {
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::CONFLICT, "{name}: {text}");
        assert!(
            text.contains("native zone rebuild required"),
            "{name}: {text}"
        );
        assert!(!text.contains("now private"), "{name}: {text}");
    }
}

#[tokio::test]
async fn native_vcs_restricted_upserts_over_hidden_descendants_fail_by_policy_alone() {
    let native = native().await;
    native
        .set_rules(&[("/secret/**", "private"), ("/docs/private.txt", "private")])
        .await;
    let attempt = || async {
        native
            .post(
                "prepare",
                "public",
                Some(&member()),
                &PrepareRequest {
                    base_change_id: None,
                    expected_zone_seqs: BTreeMap::new(),
                    ops: vec![upsert("/docs", b"file\n")],
                    candidate_objects: Vec::new(),
                },
            )
            .await
    };
    let absent = attempt().await;
    let hidden = b"hidden\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/private.txt", &hidden)],
            vec![upload(&hidden)],
        )
        .await;
    let existing = attempt().await;
    assert_eq!(absent.0, StatusCode::BAD_REQUEST);
    assert_eq!(absent, existing);
    assert!(
        String::from_utf8_lossy(&absent.1).contains("request view cannot change path /docs"),
        "{}",
        String::from_utf8_lossy(&absent.1)
    );
}

#[tokio::test]
async fn native_vcs_reserves_workspace_marker_paths() {
    let native = native().await;
    for path in ["/.scope-workspace.json", "/.scope-workspace.json/file.txt"] {
        let (status, body) = native
            .post(
                "prepare",
                "private",
                Some(&owner()),
                &PrepareRequest {
                    base_change_id: None,
                    expected_zone_seqs: BTreeMap::new(),
                    ops: vec![upsert(path, b"marker\n")],
                    candidate_objects: Vec::new(),
                },
            )
            .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{path}: {}",
            String::from_utf8_lossy(&body)
        );
    }
    assert_eq!(
        native.frontier().await.get(&zone("public")).copied(),
        Some(0)
    );
}

#[tokio::test]
async fn native_vcs_reads_fail_closed_when_reclassification_uses_unicode_spelling() {
    let native = native().await;
    let secret = b"unicode reclassified secret\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/cafe\u{0301}.md", &secret)],
            vec![upload(&secret)],
        )
        .await;
    native
        .set_rules(&[
            ("/secret/**", "private"),
            ("/Docs/Caf\u{00e9}.md", "private"),
        ])
        .await;
    let open = OpenRequest {
        ref_name: "main".into(),
        include_history: true,
    };
    let sync = SyncRequest {
        ref_name: "main".into(),
        frontier: BTreeMap::new(),
        include_objects: true,
    };
    for (name, (status, body)) in [
        (
            "open",
            native.post("open", "public", Some(&member()), &open).await,
        ),
        (
            "sync",
            native.post("sync", "public", Some(&member()), &sync).await,
        ),
    ] {
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::CONFLICT, "{name}: {text}");
        assert!(
            !text.contains("unicode reclassified secret"),
            "{name}: {text}"
        );
    }
}

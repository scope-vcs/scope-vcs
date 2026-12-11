use super::*;
use serde_json::{Value, json};

impl Native {
    pub(in crate::workflow_tests) async fn set_rules(&self, rules: &[(&str, &str)]) {
        self.set_policy("public", rules).await;
    }

    pub(super) async fn set_policy(&self, default_zone: &str, rules: &[(&str, &str)]) {
        let default_zone = zone(default_zone);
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
                repo.repo_config.files.default = default_zone;
                repo.repo_config.files.rules = rules;
                repo.repo_config.validate().unwrap();
                repo.bump_content_version();
            })
            .await
            .unwrap();
    }

    pub(super) async fn frontier(&self) -> BTreeMap<ZoneId, u64> {
        self.open("private", &owner())
            .await
            .zones
            .into_iter()
            .map(|summary| (summary.zone, summary.head_seq))
            .collect()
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
                    "expected_zone_seqs": {},
                    "ops": ops,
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
                    expected_zone_seqs: BTreeMap::new(),
                    ops: vec![upsert("/docs", b"file\n")],
                    expected_incarnation_id: None,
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

pub(super) async fn assert_public_reads_hide(
    native: &Native,
    path: &str,
    secret: &[u8],
    slab_id: Option<&str>,
) {
    let secret_id = blob_id(secret);
    let opened = native.open("public", &member()).await;
    assert!(!manifest_paths(&opened, "public").contains(&path.to_string()));
    let (status, body) = native
        .post(
            "sync",
            "public",
            Some(&member()),
            &SyncRequest {
                snapshot_id: None,
                checkout: None,
                ref_name: "main".into(),
                frontier: BTreeMap::new(),
                include_objects: true,
            },
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let opened_frontier = opened
        .zones
        .iter()
        .map(|summary| (summary.zone.clone(), summary.head_seq))
        .collect::<BTreeMap<_, _>>();
    let synced: SyncResponse = native
        .ok(
            "sync",
            "public",
            &member(),
            &SyncRequest {
                snapshot_id: None,
                checkout: None,
                ref_name: "main".into(),
                frontier: opened_frontier,
                include_objects: true,
            },
        )
        .await;
    assert!(
        synced
            .objects
            .iter()
            .all(|object| object.id != secret_id && object.bytes != secret)
    );
    let stored_deltas = native
        .state
        .metadata
        .native_vcs()
        .zone_deltas_after(
            TEST_REPO_ID,
            &zone("public"),
            0,
            i64::MAX as u64,
            scope_postgres::db::NativeDeltaPageLimit {
                max_deltas: 256,
                max_ops: 8_192,
                max_bytes: 8 * 1024 * 1024,
                allow_first_oversized: true,
            },
        )
        .await
        .unwrap();
    for op in stored_deltas.deltas.iter().flat_map(|delta| &delta.ops) {
        assert_ne!(op.path().as_str(), path);
        if let DeltaOp::Upsert { object_id, .. } = op {
            assert_ne!(*object_id, secret_id);
        }
    }
    assert!(
        native
            .objects("public", &member(), vec![secret_id])
            .await
            .is_empty()
    );
    if let Some(slab_id) = slab_id {
        let uri = routes::vcs_slab("public", TEST_REPO_OWNER, TEST_REPO_NAME, "public", slab_id);
        let (status, body) = native.call("GET", &uri, Some(&member()), None).await;
        if status == StatusCode::OK {
            let frames = scope_vcs::decode_object_frames(&body, u64::MAX).unwrap();
            assert!(
                frames
                    .iter()
                    .all(|(id, bytes)| *id != secret_id && bytes != secret)
            );
        } else {
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
    }
}

#[tokio::test]
async fn native_vcs_rebuild_purges_deleted_public_history_that_turns_private() {
    let native = native().await;
    let secret = b"deleted but still in public history\n".to_vec();
    let big = (0..300 * 1024)
        .map(|index| (index as u8).wrapping_mul(17).wrapping_add(3))
        .collect::<Vec<u8>>();
    native
        .push(
            "private",
            &owner(),
            &[
                upsert("/docs/old.txt", &secret),
                upsert("/assets/big.bin", &big),
            ],
            vec![upload(&secret), upload(&big)],
        )
        .await;
    native
        .push(
            "private",
            &owner(),
            &[DeltaOp::Delete {
                path: ScopePath::parse("/docs/old.txt").unwrap(),
            }],
            Vec::new(),
        )
        .await;
    let synced = native.sync("public", &member(), true).await;
    let slab_id = synced.published_slabs[0].slab_id.clone();

    native
        .set_rules(&[("/secret/**", "private"), ("/docs/old.txt", "private")])
        .await;
    assert_public_reads_hide(&native, "/docs/old.txt", &secret, Some(&slab_id)).await;
}

#[tokio::test]
async fn native_vcs_apply_rejects_a_ticket_prepared_under_an_older_policy() {
    let native = native().await;
    let contents = b"prepared before the policy change\n".to_vec();
    let ops = [upsert("/docs/new.txt", &contents)];
    let ticket = native.prepare("public", &member(), &ops).await;
    native
        .set_rules(&[("/secret/**", "private"), ("/internal/**", "private")])
        .await;
    let (status, body) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id,
            &ops,
            vec![upload(&contents)],
        )
        .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("policy changed"), "{text}");
    assert_eq!(native.frontier().await.get(&zone("public")), Some(&0));
}

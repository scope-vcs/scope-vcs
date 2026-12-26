use super::{
    requests::{README, repo_uri, revision},
    *,
};
use crate::workflow_tests::git_client::ViewRepo;
use scope_postgres::db::{NativeCommit, NativeZoneCommit};
use scope_vcs::ChangeId;

const LIMIT: &str = "a file path can be at most 2048 bytes";

fn overlong() -> String {
    format!("/{}file.txt", "a-folder-name/".repeat(150))
}

fn message(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Native {
    async fn main_already_holds(&self, path: &str) {
        let repo = find_repo(&self.state, TEST_REPO_OWNER, TEST_REPO_NAME).await;
        let config = repo.unwrap().repo_config;
        let store = self.state.metadata.native_vcs();
        let main = store.main_state(TEST_REPO_ID).await.unwrap().unwrap();
        let commit = NativeCommit {
            repo_id: TEST_REPO_ID.to_string(),
            incarnation_id: self.incarnation().await,
            policy_digest: scope_vcs::policy_digest(&config),
            repo_config: config,
            change_id: ChangeId::random().unwrap(),
            author_id: test_owner_id(),
            message: "before the limit".to_string(),
            occurred_at_unix: 1,
            zones: vec![NativeZoneCommit {
                zone: zone("public"),
                expected_head: main.zone_seqs[&zone("public")],
                history_base_seq: None,
                ops: vec![upsert(path, README)],
            }],
            slabs: Vec::new(),
            objects: Vec::new(),
        };
        store.commit(commit).await.unwrap();
    }

    async fn refused(&self, ops: &[DeltaOp]) -> (StatusCode, String) {
        let request = PrepareRequest {
            expected_zone_seqs: BTreeMap::new(),
            ops: ops.to_vec(),
            expected_incarnation_id: None,
        };
        let (status, bytes) = self
            .post("prepare", "private", Some(&owner()), &request)
            .await;
        (status, message(&bytes))
    }
}

#[tokio::test]
async fn a_path_stored_before_the_limit_stays_readable_and_can_be_moved() {
    let native = native().await;
    native.seed_main().await;
    let stored = overlong();
    native.main_already_holds(&stored).await;

    let uri = format!("{}?path={}", repo_uri("files/content"), &stored[1..]);
    let shown = native.json_ok("GET", &uri, &owner(), None).await;
    assert!(shown.to_string().contains("one\\ntwo"), "{shown}");
    let (status, reason) = native.refused(&[upsert(&stored, b"edited\n")]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{reason}");
    assert!(reason.contains(LIMIT), "{reason}");

    let moved = [
        DeltaOp::Delete {
            path: ScopePath::parse(&stored).unwrap(),
        },
        upsert("/short.txt", README),
    ];
    native.push("private", &owner(), &moved, Vec::new()).await;
    assert_eq!(native.main_file(&stored).await, None);
    assert_eq!(native.main_file("/short.txt").await.unwrap(), README);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlong_paths_are_refused_from_requests_and_git() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let deep = bridge
        .native
        .start_request_id(&owner, "deep", "private")
        .await;
    let body = revision(vec![upsert(&overlong(), b"x\n")], vec![upload(b"x\n")]);
    let (status, bytes) = bridge
        .native
        .upload_revision("private", &owner, &deep, &body)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message(&bytes).contains(LIMIT), "{}", message(&bytes));

    bridge.clone_ok("private", Some(&owner), "work").await;
    bridge
        .commit("work", &[(&overlong()[1..], "x\n")], "Deep")
        .await;
    let before = bridge.frontier().await;
    for target in ["HEAD:refs/requests/deep", "HEAD:refs/heads/main"] {
        let push = ("work", owner.as_str(), "private");
        bridge.push_err(push, target, LIMIT).await;
    }
    assert_eq!(bridge.frontier().await, before);
}

#[tokio::test]
async fn a_change_is_refused_before_its_folders_overwhelm_the_database() {
    let native = native().await;
    let folders = "d/".repeat(1_000);
    let shared = (0..200).map(|file| upsert(&format!("/{folders}{file}"), README));
    native
        .prepare("private", &owner(), &shared.collect::<Vec<_>>())
        .await;
    let separate = (0..100).map(|file| upsert(&format!("/{file}/{folders}f"), README));
    let (status, reason) = native.refused(&separate.collect::<Vec<_>>()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{reason}");
    assert!(reason.contains("at most 100000 folders"), "{reason}");
}

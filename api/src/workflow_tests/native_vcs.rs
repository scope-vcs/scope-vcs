use super::*;
use scope_api_contract::routes;
use scope_domain::repo_config::RepoConfigFileRule;
use scope_vcs::{
    ApplyRequest, ApplyResponse, DeltaOp, FileMode, OpenRequest, OpenResponse, PrepareRequest,
    PrepareResponse, SyncRequest, SyncResponse, UploadedObject, ZoneManifest, blob_id,
};
use serde::{Serialize, de::DeserializeOwned};

mod archive;
mod backends;
mod busy_repository;
mod checkout;
mod dependencies;
mod git_bridge;
mod landed_changes;
mod long_paths;
mod payload_trimming;
mod policy;
mod public;
mod rebuild;
mod redaction;
mod request_files;
mod request_hardening;
mod request_listing;
mod request_parity;
pub(super) mod requests;
mod slab_cache;
mod slabs;
mod stale_reads;
mod stale_request_pushes;
mod web;

pub(super) const MEMBER_SUBJECT: &str = "user_native_member";
pub(super) const MEMBER_EMAIL: &str = "native-member@example.com";

#[derive(Clone)]
pub(super) struct Native {
    pub(super) state: AppState,
    pub(super) app: axum::Router,
}

pub(super) fn native_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".to_string(),
        zone: zone("private"),
    }]
    .into();
    config.validate().unwrap();
    config
}

pub(super) async fn native_with(lifecycle: RepoLifecycleState) -> Native {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let pusher = RepositoryMemberPermissions {
        can_push: true,
        can_change_file_visibility: false,
        view: view("public"),
    };
    let identity = (MEMBER_SUBJECT, "native-member", MEMBER_EMAIL);
    add_test_member(&state, identity, pusher).await;
    mutate_test_repo(&state, move |repo| {
        repo.repo_config = native_config();
        repo.bump_content_version();
        repo.record.lifecycle_state = lifecycle;
    })
    .await;
    Native::of(state)
}

pub(super) async fn native() -> Native {
    native_with(RepoLifecycleState::Ready).await
}

pub(super) fn owner() -> String {
    bearer_header()
}

pub(super) fn member() -> String {
    bearer_header_for(MEMBER_SUBJECT, MEMBER_EMAIL)
}

pub(super) fn upsert(path: &str, contents: &[u8]) -> DeltaOp {
    DeltaOp::Upsert {
        path: ScopePath::parse(path).unwrap(),
        mode: FileMode::Regular,
        object_id: blob_id(contents),
        size_bytes: contents.len() as u64,
    }
}

pub(super) fn upload(contents: &[u8]) -> UploadedObject {
    UploadedObject {
        object_id: blob_id(contents),
        bytes: contents.to_vec(),
    }
}

impl Native {
    pub(super) fn of(state: AppState) -> Self {
        Self {
            app: router(state.clone()),
            state,
        }
    }

    pub(super) async fn call(
        &self,
        method: &str,
        uri: &str,
        bearer: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Vec<u8>) {
        self.app
            .request(method, uri, bearer, body.as_deref())
            .bytes_with_limit(64 * 1024 * 1024)
            .await
    }

    pub(super) async fn post<T: Serialize>(
        &self,
        action: &str,
        view: &str,
        bearer: Option<&str>,
        body: &T,
    ) -> (StatusCode, Vec<u8>) {
        let body = serde_json::to_string(body).unwrap();
        self.call("POST", &action_uri(action, view), bearer, Some(body))
            .await
    }

    pub(super) async fn ok<T: Serialize, R: DeserializeOwned>(
        &self,
        action: &str,
        view: &str,
        bearer: &str,
        body: &T,
    ) -> R {
        let (status, bytes) = self.post(action, view, Some(bearer), body).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap()
    }

    pub(super) async fn prepare(
        &self,
        view: &str,
        bearer: &str,
        ops: &[DeltaOp],
    ) -> PrepareResponse {
        self.ok(
            "prepare",
            view,
            bearer,
            &PrepareRequest {
                expected_zone_seqs: BTreeMap::new(),
                ops: ops.to_vec(),
                expected_incarnation_id: None,
            },
        )
        .await
    }

    pub(super) async fn apply_raw(
        &self,
        view: &str,
        bearer: &str,
        ticket_id: String,
        ops: &[DeltaOp],
        uploads: Vec<UploadedObject>,
    ) -> (StatusCode, Vec<u8>) {
        let request = ApplyRequest {
            ticket_id,
            message: "native change".into(),
            ops: ops.to_vec(),
            uploaded_objects: uploads,
        };
        self.post("apply", view, Some(bearer), &request).await
    }

    pub(super) async fn push(
        &self,
        view: &str,
        bearer: &str,
        ops: &[DeltaOp],
        uploads: Vec<UploadedObject>,
    ) -> ApplyResponse {
        let ticket = self.prepare(view, bearer, ops).await;
        let (status, bytes) = self
            .apply_raw(view, bearer, ticket.ticket_id, ops, uploads)
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap()
    }

    pub(super) async fn push_files(
        &self,
        view: &str,
        bearer: &str,
        files: &[(&str, &[u8])],
    ) -> ApplyResponse {
        let ops = files
            .iter()
            .map(|(path, contents)| upsert(path, contents))
            .collect::<Vec<_>>();
        let uploads = files.iter().map(|(_, contents)| upload(contents)).collect();
        self.push(view, bearer, &ops, uploads).await
    }

    pub(super) async fn open(&self, view: &str, bearer: &str) -> OpenResponse {
        let request = OpenRequest::head(true);
        self.ok("open", view, bearer, &request).await
    }

    pub(super) async fn incarnation(&self) -> String {
        self.open("private", &owner()).await.incarnation_id.unwrap()
    }

    pub(super) async fn sync(
        &self,
        view: &str,
        bearer: &str,
        include_objects: bool,
    ) -> SyncResponse {
        let request = SyncRequest {
            snapshot_id: None,
            checkout: None,
            ref_name: "main".into(),
            frontier: BTreeMap::new(),
            include_objects,
        };
        self.ok("sync", view, bearer, &request).await
    }
}

pub(super) fn action_uri(action: &str, view: &str) -> String {
    match action {
        "open" => routes::vcs_open(view, TEST_REPO_OWNER, TEST_REPO_NAME),
        "sync" => routes::vcs_sync(view, TEST_REPO_OWNER, TEST_REPO_NAME),
        "prepare" => routes::vcs_prepare(view, TEST_REPO_OWNER, TEST_REPO_NAME),
        "apply" => routes::vcs_apply(view, TEST_REPO_OWNER, TEST_REPO_NAME),
        _ => routes::vcs_objects(view, TEST_REPO_OWNER, TEST_REPO_NAME),
    }
}

pub(super) fn manifest_paths(open: &OpenResponse, zone_name: &str) -> Vec<String> {
    open.inline_manifests
        .get(&zone(zone_name))
        .map(|bytes| {
            ZoneManifest::decode_canonical(bytes)
                .unwrap()
                .entries()
                .iter()
                .map(|entry| entry.path.as_str().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn native_vcs_pushes_and_syncs_each_view_through_only_its_zones() {
    let native = native().await;
    let readme = b"# public readme\n".to_vec();
    let key = b"private key material\n".to_vec();
    let files: &[(&str, &[u8])] = &[("/README.md", &readme), ("/secret/key.txt", &key)];
    let pushed = native.push_files("private", &owner(), files).await;
    assert_eq!(pushed.merged_paths, 2);
    assert_eq!(
        pushed.frontier,
        BTreeMap::from([(zone("private"), 1), (zone("public"), 1)])
    );

    let full = native.open("private", &owner()).await;
    assert_eq!(full.zones.len(), 2);
    assert_eq!(manifest_paths(&full, "private"), ["/secret/key.txt"]);
    assert_eq!(manifest_paths(&full, "public"), ["/README.md"]);
    assert_eq!(full.change_id, Some(pushed.change_id));

    let public = native.open("public", &member()).await;
    assert_eq!(
        public
            .zones
            .iter()
            .map(|zone| zone.zone.as_str())
            .collect::<Vec<_>>(),
        ["public"]
    );
    assert!(!public.inline_manifests.contains_key(&zone("private")));
    assert_eq!(manifest_paths(&public, "public"), ["/README.md"]);

    let synced = native.sync("public", &member(), true).await;
    assert_eq!(synced.frontier, BTreeMap::from([(zone("public"), 1)]));
    assert_eq!(synced.deltas.len(), 1);
    assert_eq!(synced.objects.len(), 1);
    assert_eq!(synced.objects[0].bytes, readme);
    assert!(!String::from_utf8_lossy(&serde_json::to_vec(&synced).unwrap()).contains("secret"));

    let docs = b"member docs\n".to_vec();
    let member_push = native
        .push_files("public", &member(), &[("/docs/a.md", &docs)])
        .await;
    assert_eq!(member_push.frontier, BTreeMap::from([(zone("public"), 2)]));
    let (status, _) = native
        .post(
            "open",
            "private",
            Some(&member()),
            &OpenRequest::head(false),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let cli = cli_bearer(&native.app).await;
    let full_sync = native.sync("private", &cli, true).await;
    assert_eq!(
        full_sync.frontier,
        BTreeMap::from([(zone("private"), 1), (zone("public"), 2)])
    );
    assert_eq!(full_sync.objects.len(), 3);
    let token = cli.trim_start_matches("Bearer ");
    let basic = format!("Basic {}", BASE64.encode(format!("scope:{token}")));
    let basic_sync = native.sync("private", &basic, false).await;
    assert_eq!(basic_sync.frontier, full_sync.frontier);
    assert!(basic_sync.objects.is_empty());
    let anonymous = SyncRequest {
        snapshot_id: None,
        checkout: None,
        ref_name: "main".into(),
        frontier: BTreeMap::new(),
        include_objects: false,
    };
    let (status, body) = native.post("sync", "public", None, &anonymous).await;
    assert_eq!(status, StatusCode::OK);
    let anonymous_sync = serde_json::from_slice::<SyncResponse>(&body).unwrap();
    assert_eq!(
        anonymous_sync.frontier,
        BTreeMap::from([(zone("public"), 2)])
    );
    let (status, _) = native.post("sync", "private", None, &anonymous).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn native_vcs_rejects_protected_and_hidden_paths_by_rule_alone() {
    let native = native().await;
    let key = b"key\n".to_vec();
    native
        .push_files("private", &owner(), &[("/secret/key.txt", &key)])
        .await;
    let prepare = |path: &str| PrepareRequest {
        expected_zone_seqs: BTreeMap::new(),
        ops: vec![upsert(path, b"x")],
        expected_incarnation_id: None,
    };
    let existing = native
        .post(
            "prepare",
            "public",
            Some(&member()),
            &prepare("/secret/key.txt"),
        )
        .await;
    let absent = native
        .post(
            "prepare",
            "public",
            Some(&member()),
            &prepare("/secret/absent.txt"),
        )
        .await;
    assert_eq!(existing.0, StatusCode::BAD_REQUEST);
    assert_eq!(absent.0, StatusCode::BAD_REQUEST);
    let existing_text = String::from_utf8_lossy(&existing.1).replace("key.txt", "_");
    let absent_text = String::from_utf8_lossy(&absent.1).replace("absent.txt", "_");
    assert_eq!(existing_text, absent_text);
    for (view, bearer, path) in [
        ("public", member(), "/.scope/config.json"),
        ("public", member(), "/AGENTS.md"),
        ("public", owner(), "/AGENTS.md"),
        ("private", owner(), "/agents.md"),
        ("private", owner(), "/docs/AGENTS.md"),
        ("private", owner(), "/docs/CLAUDE.md"),
        ("private", owner(), "/.scope/config.json"),
    ] {
        let (status, body) = native
            .post("prepare", view, Some(&bearer), &prepare(path))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{view} {path}");
        assert!(
            String::from_utf8_lossy(&body).contains("maintainer-controlled"),
            "{path}"
        );
    }
    let mut duplicate = prepare("/a.txt");
    duplicate.ops.push(upsert("/a.txt", b"y"));
    let (status, _) = native
        .post("prepare", "private", Some(&owner()), &duplicate)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn full_view_maintainer_can_edit_root_instructions_but_cannot_substitute_a_symlink() {
    let native = native().await;
    let maintainer = add_test_member(
        &native.state,
        ("user_full_pusher", "full-pusher", "full-pusher@example.com"),
        member_permissions(true, false),
    )
    .await;
    native
        .push_files(
            "private",
            &maintainer,
            &[("/AGENTS.md", b"Review existing patterns")],
        )
        .await;
    assert_eq!(
        native.main_file("/AGENTS.md").await.unwrap(),
        b"Review existing patterns"
    );

    let ticket = native
        .prepare("private", &maintainer, &[upsert("/AGENTS.md", b"x")])
        .await;
    let mut link = upsert("/AGENTS.md", b"x");
    if let DeltaOp::Upsert { mode, .. } = &mut link {
        *mode = FileMode::Symlink;
    }
    let (status, body) = native
        .apply_raw(
            "private",
            &maintainer,
            ticket.ticket_id,
            &[link],
            vec![upload(b"x")],
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("maintainer-controlled"));
}

#[tokio::test]
async fn native_vcs_prepare_never_reveals_private_blobs_to_public_pushers() {
    let native = native().await;
    let secret = b"only the private zone stores these bytes\n".to_vec();
    native
        .push_files("private", &owner(), &[("/secret/key.txt", &secret)])
        .await;
    let probe = PrepareRequest {
        expected_zone_seqs: BTreeMap::new(),
        ops: vec![upsert("/docs/copy.txt", &secret)],
        expected_incarnation_id: None,
    };
    let member_view: PrepareResponse = native.ok("prepare", "public", &member(), &probe).await;
    assert_eq!(member_view.missing_object_ids, [blob_id(&secret)]);
    let owner_view: PrepareResponse = native.ok("prepare", "private", &owner(), &probe).await;
    assert_eq!(owner_view.missing_object_ids, [blob_id(&secret)]);
}

#[tokio::test]
async fn native_vcs_apply_requires_possession_of_every_unpublished_object() {
    let native = native().await;
    let secret = b"hidden private object\n".to_vec();
    native
        .push_files("private", &owner(), &[("/secret/key.txt", &secret)])
        .await;
    let ops = [upsert("/docs/copy.txt", &secret)];
    let ticket = native.prepare("public", &member(), &ops).await;
    let (status, body) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id.clone(),
            &ops,
            Vec::new(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("must be uploaded"));
    let forged = UploadedObject {
        object_id: blob_id(&secret),
        bytes: b"forged".to_vec(),
    };
    let (status, _) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id.clone(),
            &ops,
            vec![forged],
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id.clone(),
            &ops,
            vec![upload(&secret), upload(b"unreferenced")],
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = native
        .apply_raw(
            "public",
            &owner(),
            ticket.ticket_id.clone(),
            &ops,
            vec![upload(&secret)],
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let request = ApplyRequest {
        ticket_id: ticket.ticket_id,
        message: "native change".into(),
        ops: ops.to_vec(),
        uploaded_objects: vec![upload(&secret)],
    };
    let original: ApplyResponse = native.ok("apply", "public", &member(), &request).await;
    let owner_public = native
        .push_files("public", &owner(), &[("/docs/owner.txt", b"o")])
        .await;
    assert_eq!(owner_public.merged_paths, 1);

    let replay: ApplyResponse = native.ok("apply", "public", &member(), &request).await;
    assert_eq!(replay, original);
    assert_ne!(replay.frontier, owner_public.frontier);
    assert_eq!(
        native
            .post("apply", "public", Some(&owner()), &request)
            .await
            .0,
        StatusCode::NOT_FOUND,
    );
    let mut changed = request.clone();
    changed.message.push('!');
    assert_eq!(
        native
            .post("apply", "public", Some(&member()), &changed)
            .await
            .0,
        StatusCode::CONFLICT,
    );
    let mut omitted = request.clone();
    omitted.uploaded_objects.clear();
    assert_eq!(
        native
            .post("apply", "public", Some(&member()), &omitted)
            .await
            .0,
        StatusCode::CONFLICT,
    );
    let reused = b"public now owns a copy\n".to_vec();
    native.push_public("/docs/one.txt", &reused).await;
    let second = [upsert("/docs/two.txt", &reused)];
    let prepared = native.prepare("public", &member(), &second).await;
    assert!(prepared.missing_object_ids.is_empty());
    let (status, _) = native
        .apply_raw("public", &member(), prepared.ticket_id, &second, Vec::new())
        .await;
    assert_eq!(status, StatusCode::OK);
    mutate_test_repo(&native.state, |repo| {
        for member in &mut repo.collaboration.members {
            member.permissions.can_push = false;
        }
    })
    .await;
    assert_eq!(
        native
            .post("apply", "public", Some(&member()), &request)
            .await
            .0,
        StatusCode::FORBIDDEN,
    );
}

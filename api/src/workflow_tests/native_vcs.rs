use super::*;
use scope_api_contract::routes;
use scope_domain::repo_config::RepoConfigFileRule;
use scope_vcs::{
    ApplyRequest, ApplyResponse, DeltaOp, FileMode, OpenRequest, OpenResponse, PrepareRequest,
    PrepareResponse, SyncRequest, SyncResponse, UPLOAD_CONTENT_TYPE, UploadRequest, UploadedObject,
    ZoneManifest, blob_id, encode_upload,
};
use serde::{Serialize, de::DeserializeOwned};

mod backends;
mod backfill;
mod dependencies;
mod git_bridge;
mod github;
mod large_scale;
mod merges;
mod policy;
mod public;
mod rebuild;
mod redaction;
mod request_hardening;
mod request_parity;
mod request_parity_policy;
pub(super) mod requests;
mod slabs;
mod stack_lineage;
mod web;

pub(super) const MEMBER_SUBJECT: &str = "user_native_member";
pub(super) const MEMBER_EMAIL: &str = "native-member@example.com";

pub(super) struct Native {
    pub(super) state: AppState,
    pub(super) app: axum::Router,
}

pub(super) fn zone(raw: &str) -> ZoneId {
    ZoneId::parse(raw).unwrap()
}

pub(super) fn native_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".to_string(),
        zone: zone("private"),
    }];
    config.validate().unwrap();
    config
}

pub(super) async fn native_with(enabled: bool, lifecycle: RepoLifecycleState) -> Native {
    let mut state = test_state_with_repo();
    cache_test_jwks(&state);
    state.native_vcs_enabled = enabled;
    let member_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", MEMBER_SUBJECT);
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(member_id.clone(), "native-member", MEMBER_EMAIL))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
            repo.repo_config = native_config();
            repo.bump_content_version();
            repo.record.lifecycle_state = lifecycle;
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                member_id,
                RepositoryMemberPermissions {
                    can_push: true,
                    can_change_file_visibility: false,
                    view: ViewId::parse("public").unwrap(),
                },
            ));
        })
        .await
        .unwrap();
    let native = Native {
        app: router(state.clone()),
        state,
    };
    native.set_backend("native").await;
    native
}

pub(super) async fn native() -> Native {
    native_with(true, RepoLifecycleState::Ready).await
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
    pub(super) async fn set_backend(&self, backend: &str) {
        self.state
            .metadata
            .admin()
            .execute_for_tests(&format!(
                "UPDATE scope_repositories SET vcs_backend = '{backend}' WHERE id = '{TEST_REPO_ID}'"
            ))
            .await
            .unwrap();
    }

    pub(super) async fn call(
        &self,
        method: &str,
        uri: &str,
        bearer: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Vec<u8>) {
        let response = api_request(self.app.clone(), method, uri, bearer, body.as_deref()).await;
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024 * 1024)
            .await
            .unwrap();
        (status, body.to_vec())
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

    pub(super) async fn send(
        &self,
        request: axum::http::request::Builder,
        bearer: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>) {
        let mut request = request.header(
            scope_api_contract::CLI_PROTOCOL_HEADER,
            scope_api_contract::CLI_PROTOCOL_VERSION,
        );
        if let Some(bearer) = bearer {
            request = request.header(AUTHORIZATION, bearer);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024 * 1024)
            .await
            .unwrap();
        (status, body.to_vec())
    }

    pub(super) async fn post_binary(
        &self,
        action: &str,
        view: &str,
        bearer: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method("POST")
            .uri(action_uri(action, view))
            .header(CONTENT_TYPE, UPLOAD_CONTENT_TYPE);
        self.send(request, bearer, body).await
    }

    pub(super) async fn post_upload<T: UploadRequest>(
        &self,
        action: &str,
        view: &str,
        bearer: &str,
        request: T,
    ) -> (StatusCode, Vec<u8>) {
        self.post_binary(action, view, Some(bearer), encode_upload(request).unwrap())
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
        "merge" => routes::vcs_merge(view, TEST_REPO_OWNER, TEST_REPO_NAME),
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
async fn native_vcs_routes_are_not_found_while_the_flag_is_off() {
    let native = native_with(false, RepoLifecycleState::Ready).await;
    let open = OpenRequest::head(false);
    for action in ["open", "sync", "prepare", "apply", "merge", "objects"] {
        let (status, _) = native.post(action, "private", Some(&owner()), &open).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{action}");
    }
    let slab = routes::vcs_slab("private", TEST_REPO_OWNER, TEST_REPO_NAME, "public", "ab");
    let (status, _) = native.call("GET", &slab, Some(&owner()), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let apply = routes::vcs_apply("private", TEST_REPO_OWNER, TEST_REPO_NAME);
    let oversized = "x".repeat(3 * 1024 * 1024);
    let (status, _) = native.call("POST", &apply, None, Some(oversized)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn native_vcs_authenticates_before_reading_large_or_invalid_bodies() {
    let native = native().await;
    let apply = routes::vcs_apply("private", TEST_REPO_OWNER, TEST_REPO_NAME);
    let open = routes::vcs_open("private", TEST_REPO_OWNER, TEST_REPO_NAME);
    let oversized_meta = "x".repeat(4 * 1024 * 1024 + 1);

    let (status, _) = native
        .call("POST", &apply, None, Some(oversized_meta.clone()))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = native
        .call("POST", &open, None, Some(oversized_meta.clone()))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = native
        .call("POST", &open, Some(&owner()), Some(oversized_meta))
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

pub(super) fn apply_request(
    ticket_id: String,
    ops: &[DeltaOp],
    uploads: Vec<UploadedObject>,
) -> ApplyRequest {
    ApplyRequest {
        ticket_id,
        message: "binary change".into(),
        ops: ops.to_vec(),
        uploaded_objects: uploads,
    }
}

#[tokio::test]
async fn native_vcs_binary_uploads_apply_after_auth_and_reject_bad_envelopes() {
    let native = native().await;
    let (status, _) = native
        .post_binary("apply", "private", None, b"SVUP garbage".to_vec())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let source = b"pub fn binary() {}\n".repeat(256);
    let ops = [upsert("/src/lib.rs", &source)];
    let ticket = native.prepare("private", &owner(), &ops).await;
    let request = apply_request(ticket.ticket_id.clone(), &ops, vec![upload(&source)]);
    let encoded = encode_upload(request.clone()).unwrap();
    assert!(encoded.len() * 10 < serde_json::to_vec(&request).unwrap().len());

    let mut tampered = encoded.clone();
    *tampered.last_mut().unwrap() ^= 1;
    let forged = encode_upload(apply_request(
        ticket.ticket_id.clone(),
        &ops,
        vec![UploadedObject {
            object_id: blob_id(&source),
            bytes: b"forged".to_vec(),
        }],
    ))
    .unwrap();
    let mut oversized = encoded.clone();
    let metadata_len = u32::from_le_bytes(oversized[6..10].try_into().unwrap()) as usize;
    let raw_len = 10 + metadata_len + 10 + 40 + 1;
    oversized[raw_len..raw_len + 8].copy_from_slice(&(48_u64 * 1024 * 1024 + 1).to_le_bytes());
    for (body, expected) in [
        (tampered, StatusCode::BAD_REQUEST),
        (forged, StatusCode::BAD_REQUEST),
        (b"not an upload".to_vec(), StatusCode::BAD_REQUEST),
        (
            encoded[..encoded.len() - 1].to_vec(),
            StatusCode::BAD_REQUEST,
        ),
        (oversized, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let (status, body) = native
            .post_binary("apply", "private", Some(&owner()), body)
            .await;
        assert_eq!(status, expected, "{}", String::from_utf8_lossy(&body));
    }

    let (status, body) = native
        .post_binary("apply", "private", Some(&owner()), encoded)
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let applied: ApplyResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(applied.merged_paths, 1);
    let synced = native.sync("public", &member(), true).await;
    assert_eq!(synced.objects.len(), 1);
    assert_eq!(synced.objects[0].bytes, source);

    let json_source = b"json still works\n".to_vec();
    let json_ops = [upsert("/json.txt", &json_source)];
    let pushed = native
        .push("private", &owner(), &json_ops, vec![upload(&json_source)])
        .await;
    assert_eq!(pushed.merged_paths, 1);
}

#[tokio::test]
async fn native_vcs_pushes_and_syncs_each_view_through_only_its_zones() {
    let native = native().await;
    let readme = b"# public readme\n".to_vec();
    let key = b"private key material\n".to_vec();
    let pushed = native
        .push(
            "private",
            &owner(),
            &[
                upsert("/README.md", &readme),
                upsert("/secret/key.txt", &key),
            ],
            vec![upload(&readme), upload(&key)],
        )
        .await;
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
        .push(
            "public",
            &member(),
            &[upsert("/docs/a.md", &docs)],
            vec![upload(&docs)],
        )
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
        .push(
            "private",
            &owner(),
            &[upsert("/secret/key.txt", &key)],
            vec![upload(&key)],
        )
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
        ("private", owner(), "/AGENTS.md"),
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
async fn native_vcs_prepare_never_reveals_private_blobs_to_public_pushers() {
    let native = native().await;
    let secret = b"only the private zone stores these bytes\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/key.txt", &secret)],
            vec![upload(&secret)],
        )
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
        .push(
            "private",
            &owner(),
            &[upsert("/secret/key.txt", &secret)],
            vec![upload(&secret)],
        )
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
    let (status, _) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id.clone(),
            &ops,
            vec![upload(&secret)],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id,
            &ops,
            vec![upload(&secret)],
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let owner_public = native
        .push(
            "public",
            &owner(),
            &[upsert("/docs/owner.txt", b"o")],
            vec![upload(b"o")],
        )
        .await;
    assert_eq!(owner_public.merged_paths, 1);

    let reused = b"public now owns a copy\n".to_vec();
    let first = [upsert("/docs/one.txt", &reused)];
    native
        .push("public", &member(), &first, vec![upload(&reused)])
        .await;
    let second = [upsert("/docs/two.txt", &reused)];
    let prepared = native.prepare("public", &member(), &second).await;
    assert!(prepared.missing_object_ids.is_empty());
    let (status, _) = native
        .apply_raw("public", &member(), prepared.ticket_id, &second, Vec::new())
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn native_vcs_tickets_bind_their_zone_sequences_and_authors() {
    let native = native().await;
    let ops = [upsert("/docs/a.txt", b"a")];
    let stale = native.prepare("public", &member(), &ops).await;
    native
        .push(
            "public",
            &member(),
            &[upsert("/docs/b.txt", b"b")],
            vec![upload(b"b")],
        )
        .await;
    let (status, body) = native
        .apply_raw(
            "public",
            &member(),
            stale.ticket_id,
            &ops,
            vec![upload(b"a")],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let rebased: ApplyResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(rebased.frontier[&zone("public")], 2);

    let ahead = PrepareRequest {
        expected_zone_seqs: BTreeMap::from([(zone("public"), 9)]),
        ops: ops.to_vec(),
        expected_incarnation_id: None,
    };
    let (status, _) = native
        .post("prepare", "public", Some(&member()), &ahead)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let overwrite = [upsert("/docs/b.txt", b"c")];
    let claimed: PrepareResponse = native
        .ok(
            "prepare",
            "public",
            &member(),
            &PrepareRequest {
                expected_zone_seqs: BTreeMap::from([(zone("public"), 0)]),
                ops: overwrite.to_vec(),
                expected_incarnation_id: None,
            },
        )
        .await;
    let (status, _) = native
        .apply_raw(
            "public",
            &member(),
            claimed.ticket_id,
            &overwrite,
            vec![upload(b"c")],
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let owner_ticket = native.prepare("private", &owner(), &ops).await;
    let (status, _) = native
        .apply_raw(
            "private",
            &member(),
            owner_ticket.ticket_id,
            &ops,
            vec![upload(b"a")],
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn native_vcs_concurrent_pushes_rebase_disjoint_paths_and_refuse_overlaps() {
    let native = native().await;
    native
        .push(
            "public",
            &member(),
            &[upsert("/README.md", b"r")],
            vec![upload(b"r")],
        )
        .await;
    let racers = [
        ("/docs/one.md", b"1".as_slice()),
        ("/src/two.rs", b"2".as_slice()),
        ("/lib", b"3".as_slice()),
        ("/lib/inner.md", b"4".as_slice()),
        ("/README.md", b"5".as_slice()),
    ];
    let mut tickets = Vec::new();
    for (path, contents) in racers {
        let ops = vec![upsert(path, contents)];
        tickets.push((
            native.prepare("public", &member(), &ops).await,
            ops,
            contents,
        ));
    }
    let mut statuses = Vec::new();
    for (ticket, ops, contents) in tickets {
        let (status, _) = native
            .apply_raw(
                "public",
                &member(),
                ticket.ticket_id,
                &ops,
                vec![upload(contents)],
            )
            .await;
        statuses.push(status);
    }
    assert_eq!(
        statuses,
        [
            StatusCode::OK,
            StatusCode::OK,
            StatusCode::OK,
            StatusCode::CONFLICT,
            StatusCode::OK,
        ]
    );
    let opened = native.open("public", &member()).await;
    assert_eq!(opened.zones[0].head_seq, 5);
    assert_eq!(
        manifest_paths(&opened, "public"),
        ["/README.md", "/docs/one.md", "/lib", "/src/two.rs"]
    );
    let same = [upsert("/docs/one.md", b"x")];
    let first = native.prepare("public", &member(), &same).await;
    let second = native.prepare("public", &member(), &same).await;
    let (status, _) = native
        .apply_raw(
            "public",
            &member(),
            first.ticket_id,
            &same,
            vec![upload(b"x")],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = native
        .apply_raw("public", &member(), second.ticket_id, &same, Vec::new())
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn native_vcs_prepare_rejects_a_stale_incarnation_and_apply_reports_policy() {
    let native = native().await;
    let incarnation = native.incarnation().await;
    let ops = [upsert("/docs/a.txt", b"a")];
    let request = |expected: &str| PrepareRequest {
        expected_zone_seqs: BTreeMap::new(),
        ops: ops.to_vec(),
        expected_incarnation_id: Some(expected.to_string()),
    };
    let (status, body) = native
        .post("prepare", "public", Some(&member()), &request("repoi_gone"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(String::from_utf8_lossy(&body).contains("clone again"));
    let ticket: PrepareResponse = native
        .ok("prepare", "public", &member(), &request(&incarnation))
        .await;
    let (status, body) = native
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id,
            &ops,
            vec![upload(b"a")],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let applied: ApplyResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        applied.policy_digest,
        scope_vcs::policy_digest(&native_config())
    );
}

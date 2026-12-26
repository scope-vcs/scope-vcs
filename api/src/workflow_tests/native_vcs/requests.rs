use super::*;
use scope_vcs::{NativeRequestRevisionRequest, NativeRequestRevisionResponse};
use serde_json::{Value, json};

pub(in crate::workflow_tests) const README: &[u8] = b"one\ntwo\nthree\n";
pub(in crate::workflow_tests) const KEY: &[u8] = b"private key material\n";

pub(in crate::workflow_tests) fn request_uri(request_id: &str, suffix: &str) -> String {
    format!(
        "{}{suffix}",
        routes::repo_request(TEST_REPO_OWNER, TEST_REPO_NAME, request_id)
    )
}

pub(in crate::workflow_tests) fn revision(
    ops: Vec<DeltaOp>,
    uploads: Vec<UploadedObject>,
) -> NativeRequestRevisionRequest {
    NativeRequestRevisionRequest {
        base_zone_seqs: BTreeMap::new(),
        ops,
        uploaded_objects: uploads,
        message: "native revision".into(),
        expected_incarnation_id: None,
        expected_base_version: None,
        base_revision_id: None,
        expected_head_oid: None,
    }
}

pub(in crate::workflow_tests) fn repo_uri(suffix: &str) -> String {
    format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/{suffix}")
}

pub(in crate::workflow_tests) fn paths(files: &Value) -> Vec<String> {
    files
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect()
}

pub(in crate::workflow_tests) fn changed_paths(changes: &Value) -> Vec<String> {
    let mut paths = paths(&changes["comparison"]["files"]);
    paths.sort_unstable();
    paths
}

impl Native {
    pub(in crate::workflow_tests) async fn json(
        &self,
        method: &str,
        uri: &str,
        bearer: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, bytes) = self
            .call(method, uri, Some(bearer), body.map(|body| body.to_string()))
            .await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    pub(in crate::workflow_tests) async fn json_ok(
        &self,
        method: &str,
        uri: &str,
        bearer: &str,
        body: Option<Value>,
    ) -> Value {
        let (status, body) = self.json(method, uri, bearer, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {uri}: {body}");
        body
    }

    pub(in crate::workflow_tests) async fn start_request_id(
        &self,
        bearer: &str,
        name: &str,
        view: &str,
    ) -> String {
        self.start_with(bearer, json!({"name": name, "view": view}))
            .await
    }

    pub(in crate::workflow_tests) async fn start_with(&self, bearer: &str, body: Value) -> String {
        let uri = routes::repo_requests(TEST_REPO_OWNER, TEST_REPO_NAME);
        let started = self.json_ok("POST", &uri, bearer, Some(body)).await;
        started["request"]["id"].as_str().unwrap().to_string()
    }

    pub(in crate::workflow_tests) async fn upload_revision(
        &self,
        view: &str,
        bearer: &str,
        request_id: &str,
        body: &NativeRequestRevisionRequest,
    ) -> (StatusCode, Vec<u8>) {
        let uri = routes::vcs_request_revisions(view, TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
        let body = serde_json::to_string(body).unwrap();
        self.call("POST", &uri, Some(bearer), Some(body)).await
    }

    pub(in crate::workflow_tests) async fn revise(
        &self,
        view: &str,
        bearer: &str,
        request_id: &str,
        body: &NativeRequestRevisionRequest,
    ) -> NativeRequestRevisionResponse {
        let (status, bytes) = self.upload_revision(view, bearer, request_id, body).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap()
    }

    pub(in crate::workflow_tests) async fn revise_files(
        &self,
        (view, bearer): (&str, &str),
        request_id: &str,
        files: &[(&str, &[u8])],
    ) -> NativeRequestRevisionResponse {
        let ops = files
            .iter()
            .map(|(path, bytes)| upsert(path, bytes))
            .collect();
        let uploads = files.iter().map(|(_, bytes)| upload(bytes)).collect();
        self.revise(view, bearer, request_id, &revision(ops, uploads))
            .await
    }

    pub(in crate::workflow_tests) async fn submit(&self, bearer: &str, request_id: &str) {
        let uri = request_uri(request_id, "/submit");
        self.json_ok("POST", &uri, bearer, Some(json!({}))).await;
    }

    pub(in crate::workflow_tests) async fn merge_request(
        &self,
        request_id: &str,
    ) -> (StatusCode, Value) {
        self.json("POST", &request_uri(request_id, "/merge"), &owner(), None)
            .await
    }

    pub(in crate::workflow_tests) async fn submit_and_merge(
        &self,
        request_id: &str,
    ) -> (StatusCode, Value) {
        self.submit(&owner(), request_id).await;
        self.merge_request(request_id).await
    }

    pub(in crate::workflow_tests) async fn changes(
        &self,
        bearer: &str,
        request_id: &str,
        query: &str,
    ) -> Value {
        let uri = format!("{}{query}", request_uri(request_id, "/changes"));
        self.json_ok("GET", &uri, bearer, None).await
    }

    pub(in crate::workflow_tests) async fn file_diff(
        &self,
        bearer: &str,
        request_id: &str,
        revision_id: &str,
        path: &str,
    ) -> (StatusCode, Value) {
        let suffix = format!("/changes/{revision_id}/file-diff");
        let uri = format!("{}?path={path}", request_uri(request_id, &suffix));
        self.json("GET", &uri, bearer, None).await
    }

    pub(in crate::workflow_tests) async fn start_stacked(
        &self,
        parent_id: &str,
        parent: &NativeRequestRevisionResponse,
        name: &str,
    ) -> String {
        let base = json!({
            "kind": "request",
            "request_id": parent_id,
            "revision_id": parent.revision_id,
            "head_oid": parent.head_oid,
        });
        self.start_with(
            &owner(),
            json!({"name": name, "view": "private", "base": base}),
        )
        .await
    }

    pub(in crate::workflow_tests) async fn prune_public(
        &self,
    ) -> scope_postgres::db::NativeHistoryPrune {
        self.state
            .metadata
            .native_vcs()
            .prune_zone_history(
                TEST_REPO_ID,
                &zone("public"),
                scope_postgres::db::NativeHistoryRetention {
                    keep_seqs: 1,
                    older_than_unix: i64::MAX,
                },
            )
            .await
            .unwrap()
            .unwrap()
    }

    pub(in crate::workflow_tests) async fn seed_main(&self) {
        self.push_files(
            "private",
            &owner(),
            &[("/README.md", README), ("/secret/key.txt", KEY)],
        )
        .await;
    }

    pub(in crate::workflow_tests) async fn main_file(&self, path: &str) -> Option<Vec<u8>> {
        let open = self.open("private", &owner()).await;
        let zone_name = if path.starts_with("/secret/") {
            "private"
        } else {
            "public"
        };
        let entry = ZoneManifest::decode_canonical(open.inline_manifests.get(&zone(zone_name))?)
            .unwrap()
            .get(&ScopePath::parse(path).unwrap())?
            .clone();
        let objects = self
            .post(
                "objects",
                "private",
                Some(&owner()),
                &scope_vcs::ObjectsRequest {
                    object_ids: vec![entry.object_id],
                },
            )
            .await
            .1;
        scope_vcs::decode_object_frames(&objects, u64::MAX)
            .unwrap()
            .into_iter()
            .next()
            .map(|(_, bytes)| bytes)
    }
}

fn is_oid(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|oid| oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[tokio::test]
async fn native_requests_start_revise_review_and_merge_onto_main() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "native-change", "private")
        .await;
    let request = native
        .json_ok("GET", &request_uri(&request_id, ""), &owner(), None)
        .await;
    let main_before = request["request"]["change"]["head_oid"].clone();
    assert!(is_oid(&main_before), "{request}");

    let edited = b"one\nTWO\nthree\nfour\n".to_vec();
    let notes = b"fresh notes\n".to_vec();
    let rotated = b"rotated key\n".to_vec();
    let files = [
        ("/README.md", &edited[..]),
        ("/docs/notes.md", &notes[..]),
        ("/secret/key.txt", &rotated[..]),
    ];
    let revised = native
        .revise_files(("private", &owner()), &request_id, &files)
        .await;
    assert_eq!(revised.head_oid.len(), 40);
    assert_eq!(
        (revised.changed_files, revised.additions, revised.deletions),
        (3, 4, 2)
    );

    let changes = native.changes(&owner(), &request_id, "").await;
    assert_eq!(
        changed_paths(&changes),
        ["README.md", "docs/notes.md", "secret/key.txt"]
    );
    assert_eq!(changes["comparison"]["head_oid"], json!(revised.head_oid));
    assert_eq!(
        changes["revisions"][0]["commits"][0]["oid"],
        json!(revised.head_oid)
    );
    let (_, diff) = native
        .file_diff(&owner(), &request_id, &revised.revision_id, "README.md")
        .await;
    assert_eq!(diff["kind"], "Modified", "{diff}");
    assert_eq!(diff["old_content"]["text"], "one\ntwo\nthree\n");
    assert_eq!(diff["new_content"]["text"], "one\nTWO\nthree\nfour\n");

    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    assert!(is_oid(&merged["request"]["merged_main_oid"]), "{merged}");
    assert_ne!(merged["request"]["merged_main_oid"], main_before);
    for (path, bytes) in files {
        assert_eq!(native.main_file(path).await.unwrap(), bytes);
    }
}

#[tokio::test]
async fn native_request_merges_three_way_with_main_and_refuse_conflicts() {
    let native = native().await;
    native.seed_main().await;
    let clean_id = native
        .start_request_id(&owner(), "native-clean", "private")
        .await;
    let clashing_id = native
        .start_request_id(&owner(), "native-clash", "private")
        .await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    native
        .revise_files(
            author,
            &clean_id,
            &[("/README.md", b"one\ntwo\nthree\nREQUEST\n")],
        )
        .await;
    native
        .revise_files(
            author,
            &clashing_id,
            &[("/README.md", b"ONE-REQUEST\ntwo\nthree\n")],
        )
        .await;
    let main_side = b"ONE\ntwo\nthree\n".to_vec();
    native
        .push_files("private", &owner(), &[("/README.md", &main_side)])
        .await;

    let (status, merged) = native.submit_and_merge(&clean_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(
        native.main_file("/README.md").await.unwrap(),
        b"ONE\ntwo\nthree\nREQUEST\n"
    );
    let (status, refused) = native.submit_and_merge(&clashing_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(refused.to_string().contains("/README.md"), "{refused}");
    let state = native
        .json_ok("GET", &request_uri(&clashing_id, ""), &owner(), None)
        .await;
    assert_ne!(state["request"]["state"], "Merged", "{state}");
}

#[tokio::test]
async fn a_checkout_older_than_a_zone_conflicts_with_files_main_added_there() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "older-checkout", "private")
        .await;
    let older = native.frontier().await;
    let partner = zone("partner");
    mutate_test_repo(&native.state, {
        let partner = partner.clone();
        move |repo| {
            let views = repo.repo_config.views();
            let zones = views.zones().iter().cloned().chain([partner.clone()]);
            repo.repo_config.views =
                scope_domain::views::Views::new(zones.collect(), views.iter().cloned().collect())
                    .unwrap();
            let rule = RepoConfigFileRule {
                path: "/partner/**".into(),
                zone: partner,
            };
            repo.repo_config.files.rules = [repo.repo_config.files.rules.to_vec(), vec![rule]]
                .concat()
                .into();
            repo.repo_config.validate().unwrap();
            repo.bump_content_version();
        }
    })
    .await;
    let plan = "/partner/plan.txt";
    native
        .push_files("private", &owner(), &[(plan, b"main plan\n")])
        .await;
    assert!(!older.contains_key(&partner));

    let ops = vec![upsert(plan, b"older plan\n")];
    let uploads = vec![upload(b"older plan\n")];
    let body = NativeRequestRevisionRequest {
        base_zone_seqs: older.clone(),
        ..revision(ops.clone(), uploads.clone())
    };
    native.revise("private", &owner(), &request_id, &body).await;
    let (request, refused) = native.submit_and_merge(&request_id).await;
    let prepare = PrepareRequest {
        expected_zone_seqs: older,
        ops: ops.clone(),
        expected_incarnation_id: None,
    };
    let ticket: PrepareResponse = native.ok("prepare", "private", &owner(), &prepare).await;
    let (pushed, _) = native
        .apply_raw("private", &owner(), ticket.ticket_id, &ops, uploads)
        .await;
    assert_eq!(
        (request, pushed),
        (StatusCode::CONFLICT, StatusCode::CONFLICT),
        "{refused}"
    );
    let open = native.open("private", &owner()).await;
    let partner = ZoneManifest::decode_canonical(&open.inline_manifests[&partner]).unwrap();
    assert_eq!(partner.entries()[0].object_id, blob_id(b"main plan\n"));
}

#[tokio::test]
async fn native_request_revisions_respect_views_and_request_access() {
    let native = native().await;
    native.seed_main().await;
    let owned_id = native
        .start_request_id(&owner(), "owner-private", "private")
        .await;
    let docs = b"docs\n".to_vec();
    let docs_revision = || revision(vec![upsert("/docs/a.md", &docs)], vec![upload(&docs)]);
    let (status, _) = native
        .upload_revision("public", &member(), &owned_id, &docs_revision())
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let public_id = native
        .start_request_id(&member(), "member-public", "public")
        .await;
    for path in ["/secret/new.txt", "/.scope/RULES.md"] {
        let (status, body) = native
            .upload_revision(
                "public",
                &member(),
                &public_id,
                &revision(vec![upsert(path, &docs)], vec![upload(&docs)]),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{path}: {}",
            String::from_utf8_lossy(&body)
        );
    }
    let ahead = NativeRequestRevisionRequest {
        base_zone_seqs: BTreeMap::from([(zone("public"), 9)]),
        ..docs_revision()
    };
    let (status, _) = native
        .upload_revision("public", &member(), &public_id, &ahead)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let revised = native
        .revise("public", &member(), &public_id, &docs_revision())
        .await;
    assert_eq!(revised.changed_files, 1);
    let changes = native.changes(&member(), &public_id, "").await;
    assert_eq!(changed_paths(&changes), ["docs/a.md"], "{changes}");
    let (status, _) = native
        .file_diff(
            &member(),
            &public_id,
            &revised.revision_id,
            "secret/key.txt",
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn native_stacked_requests_review_against_their_parent_and_retarget_on_merge() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let parent_id = native
        .start_request_id(&owner(), "native-parent", "private")
        .await;
    let parent_doc = b"parent\n".to_vec();
    let parent_revision = native
        .revise_files(author, &parent_id, &[("/docs/parent.md", &parent_doc)])
        .await;
    native.submit(&owner(), &parent_id).await;
    let child_id = native
        .start_stacked(&parent_id, &parent_revision, "native-child")
        .await;
    let child_doc = b"child\n".to_vec();
    native
        .revise_files(
            author,
            &child_id,
            &[
                ("/docs/parent.md", &parent_doc),
                ("/docs/child.md", &child_doc),
            ],
        )
        .await;
    let changes = native.changes(&owner(), &child_id, "").await;
    assert_eq!(changed_paths(&changes), ["docs/child.md"], "{changes}");

    let (status, merged) = native.merge_request(&parent_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let retargeted = native
        .json_ok("GET", &request_uri(&child_id, ""), &owner(), None)
        .await;
    assert_eq!(
        retargeted["request"]["change"]["base"]["kind"], "main",
        "{retargeted}"
    );

    let child_edit = b"child edited\n".to_vec();
    native
        .revise_files(author, &child_id, &[("/docs/child.md", &child_edit)])
        .await;
    let pushed = native
        .changes(&owner(), &child_id, "?comparison=push")
        .await;
    assert_eq!(changed_paths(&pushed), ["docs/child.md"], "{pushed}");
    let (status, merged) = native.submit_and_merge(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(
        native.main_file("/docs/parent.md").await.unwrap(),
        parent_doc
    );
    assert_eq!(
        native.main_file("/docs/child.md").await.unwrap(),
        child_edit
    );
}

#[tokio::test]
async fn a_stacked_push_moves_to_a_newer_parent_only_when_it_names_that_parent() {
    let native = native().await;
    native.seed_main().await;
    let bearer = owner();
    let author = ("private", bearer.as_str());
    let parent_id = native
        .start_request_id(&owner(), "native-parent", "private")
        .await;
    let first = native
        .revise_files(author, &parent_id, &[("/README.md", b"one\ntwo\nPARENT\n")])
        .await;
    native.submit(&owner(), &parent_id).await;
    let child_id = native
        .start_stacked(&parent_id, &first, "native-child")
        .await;
    let newer = native
        .revise_files(
            author,
            &parent_id,
            &[("/README.md", b"one\ntwo\nNEWER PARENT\n")],
        )
        .await;

    let push = |base_revision_id, contents: &[u8]| NativeRequestRevisionRequest {
        base_revision_id,
        ..revision(vec![upsert("/README.md", contents)], vec![upload(contents)])
    };
    let unaware = push(None, b"CHILD\ntwo\nPARENT\n");
    let (status, refused) = native
        .upload_revision("private", &owner(), &child_id, &unaware)
        .await;
    let refused = String::from_utf8_lossy(&refused);
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    let mut restacked = push(
        Some(newer.revision_id.clone()),
        b"CHILD\ntwo\nNEWER PARENT\n",
    );
    let saved = native
        .revise("private", &owner(), &child_id, &restacked)
        .await;
    let mut same_files = push(None, b"one\ntwo\nNEWER PARENT\n");
    same_files.message = "parent with the same files".into();
    let newest = native
        .revise("private", &owner(), &parent_id, &same_files)
        .await;
    assert_ne!(newer.revision_id, newest.revision_id);
    restacked.expected_head_oid = Some(saved.head_oid);
    restacked.base_revision_id = Some(newest.revision_id.clone());
    native
        .revise("private", &owner(), &child_id, &restacked)
        .await;
    let child = native
        .json_ok("GET", &request_uri(&child_id, ""), &owner(), None)
        .await;
    assert_eq!(
        child["request"]["change"]["base"]["revision_id"],
        json!(newest.revision_id)
    );
}

#[tokio::test]
async fn native_request_merges_refuse_revisions_pushed_under_an_older_visibility_policy() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "relabeled", "private")
        .await;
    native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/plans/launch.md", b"launch plan\n")],
        )
        .await;
    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;
    let (status, refused) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused.to_string().contains("visibility changed"),
        "{refused}"
    );
    assert_eq!(native.main_file("/plans/launch.md").await, None);
}

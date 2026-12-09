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
    }
}

pub(in crate::workflow_tests) fn changed_paths(changes: &Value) -> Vec<String> {
    let mut paths = changes["comparison"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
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
        let window = crate::config::NativeHistoryWindow {
            keep_seqs: 1,
            keep_seconds: -3600,
        };
        crate::vcs::compaction::prune_zone_history(
            &self.state,
            TEST_REPO_ID,
            &zone("public"),
            window,
        )
        .await
        .unwrap()
        .unwrap()
    }

    pub(in crate::workflow_tests) async fn seed_main(&self) {
        self.push(
            "private",
            &owner(),
            &[upsert("/README.md", README), upsert("/secret/key.txt", KEY)],
            vec![upload(README), upload(KEY)],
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
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", &main_side)],
            vec![upload(&main_side)],
        )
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
async fn native_restricted_view_requests_merge_and_report_readable_diff_stats() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&member(), "member-docs", "public")
        .await;
    let readme = b"one\ntwo\nthree\nmember\n".to_vec();
    native
        .revise_files(
            ("public", &member()),
            &request_id,
            &[("/README.md", &readme)],
        )
        .await;
    native.submit(&member(), &request_id).await;
    let listed = native
        .json_ok(
            "GET",
            &routes::repo_requests(TEST_REPO_OWNER, TEST_REPO_NAME),
            &member(),
            None,
        )
        .await;
    assert!(listed.to_string().contains("\"additions\":1"), "{listed}");
    let (status, merged) = native.merge_request(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(native.main_file("/README.md").await.unwrap(), readme);
    assert_eq!(native.main_file("/secret/key.txt").await.unwrap(), KEY);
}

#[tokio::test]
async fn native_request_auto_merge_lands_the_authorized_revision() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "native-auto", "private")
        .await;
    let notes = b"auto merged\n".to_vec();
    let revised = native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/auto.md", &notes)],
        )
        .await;
    native.submit(&owner(), &request_id).await;
    let auto_merge = request_uri(&request_id, "/auto-merge");
    let ready = native.json_ok("GET", &auto_merge, &owner(), None).await;
    assert_eq!(ready["head_oid"], json!(revised.head_oid), "{ready}");
    let body = json!({
        "expected_revision_id": ready["revision_id"],
        "expected_head_oid": revised.head_oid,
    });
    let active = native
        .json_ok("POST", &auto_merge, &owner(), Some(body))
        .await;
    assert_eq!(active["intent"]["status"], "Active", "{active}");
    let merged = crate::use_cases::request_auto_merge::reconcile_once(&native.state, unix_now())
        .await
        .unwrap();
    assert_eq!(merged, 1);
    let fulfilled = native.json_ok("GET", &auto_merge, &owner(), None).await;
    assert_eq!(fulfilled["intent"]["status"], "Fulfilled", "{fulfilled}");
    assert_eq!(native.main_file("/docs/auto.md").await.unwrap(), notes);
}

#[tokio::test]
async fn native_history_pruning_keeps_objects_that_open_requests_still_reference() {
    let native = native().await;
    let first = b"first\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert("/a.txt", &first)],
            vec![upload(&first)],
        )
        .await;
    let request_id = native
        .start_request_id(&owner(), "keeps-objects", "private")
        .await;
    let reuse = || revision(vec![upsert("/b.txt", &first)], Vec::new());
    native
        .revise("private", &owner(), &request_id, &reuse())
        .await;
    for version in [&b"second\n"[..], b"third\n"] {
        native
            .push(
                "public",
                &member(),
                &[upsert("/a.txt", version)],
                vec![upload(version)],
            )
            .await;
    }
    let pruned = native.prune_public().await;
    assert_eq!((pruned.floor_seq, pruned.objects), (2, 0));
    native
        .revise("private", &owner(), &request_id, &reuse())
        .await;
    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(native.main_file("/b.txt").await.unwrap(), first);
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

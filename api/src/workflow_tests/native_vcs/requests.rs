use super::*;
use scope_vcs::{NativeRequestRevisionRequest, NativeRequestRevisionResponse};
use serde_json::{Value, json};

const README: &[u8] = b"one\ntwo\nthree\n";
const KEY: &[u8] = b"private key material\n";

fn request_uri(request_id: &str, suffix: &str) -> String {
    format!(
        "{}{suffix}",
        routes::repo_request(TEST_REPO_OWNER, TEST_REPO_NAME, request_id)
    )
}

fn revision(ops: Vec<DeltaOp>, uploads: Vec<UploadedObject>) -> NativeRequestRevisionRequest {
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

impl Native {
    async fn json(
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

    async fn json_ok(&self, method: &str, uri: &str, bearer: &str, body: Option<Value>) -> Value {
        let (status, body) = self.json(method, uri, bearer, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {uri}: {body}");
        body
    }

    async fn start_request(&self, bearer: &str, name: &str, view: &str) -> Value {
        let uri = routes::repo_requests(TEST_REPO_OWNER, TEST_REPO_NAME);
        let body = json!({"name": name, "view": view});
        self.json_ok("POST", &uri, bearer, Some(body)).await["request"].clone()
    }

    async fn upload_revision(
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

    async fn revise(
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

    async fn submit_and_merge(&self, request_id: &str) -> (StatusCode, Value) {
        self.json_ok(
            "POST",
            &request_uri(request_id, "/submit"),
            &owner(),
            Some(json!({})),
        )
        .await;
        self.json("POST", &request_uri(request_id, "/merge"), &owner(), None)
            .await
    }

    async fn seed_main(&self) {
        self.push(
            "private",
            &owner(),
            &[upsert("/README.md", README), upsert("/secret/key.txt", KEY)],
            vec![upload(README), upload(KEY)],
        )
        .await;
    }

    async fn main_file(&self, path: &str) -> Option<Vec<u8>> {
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
    let request = native
        .start_request(&owner(), "native-change", "private")
        .await;
    let request_id = request["id"].as_str().unwrap().to_string();
    assert!(is_oid(&request["change"]["head_oid"]), "{request}");
    let main_before = request["change"]["head_oid"].clone();

    let edited = b"one\nTWO\nthree\nfour\n".to_vec();
    let notes = b"fresh notes\n".to_vec();
    let rotated = b"rotated key\n".to_vec();
    let revised = native
        .revise(
            "private",
            &owner(),
            &request_id,
            &revision(
                vec![
                    upsert("/README.md", &edited),
                    upsert("/docs/notes.md", &notes),
                    upsert("/secret/key.txt", &rotated),
                ],
                vec![upload(&edited), upload(&notes), upload(&rotated)],
            ),
        )
        .await;
    assert_eq!(revised.head_oid.len(), 40);
    assert_eq!(
        (revised.changed_files, revised.additions, revised.deletions),
        (3, 4, 2)
    );

    let changes = native
        .json_ok("GET", &request_uri(&request_id, "/changes"), &owner(), None)
        .await;
    let files = changes["comparison"]["files"].as_array().unwrap();
    let mut paths = files
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    paths.sort_unstable();
    assert_eq!(paths, ["README.md", "docs/notes.md", "secret/key.txt"]);
    assert_eq!(changes["comparison"]["head_oid"], json!(revised.head_oid));
    assert_eq!(
        changes["revisions"][0]["commits"][0]["oid"],
        json!(revised.head_oid)
    );
    let diff = native
        .json_ok(
            "GET",
            &format!(
                "{}?path=README.md",
                request_uri(
                    &request_id,
                    &format!("/changes/{}/file-diff", revised.revision_id)
                )
            ),
            &owner(),
            None,
        )
        .await;
    assert_eq!(diff["kind"], "Modified", "{diff}");
    assert_eq!(diff["old_content"]["text"], "one\ntwo\nthree\n");
    assert_eq!(diff["new_content"]["text"], "one\nTWO\nthree\nfour\n");

    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    assert!(is_oid(&merged["request"]["merged_main_oid"]), "{merged}");
    assert_ne!(merged["request"]["merged_main_oid"], main_before);
    assert_eq!(native.main_file("/README.md").await.unwrap(), edited);
    assert_eq!(native.main_file("/docs/notes.md").await.unwrap(), notes);
    assert_eq!(native.main_file("/secret/key.txt").await.unwrap(), rotated);
}

#[tokio::test]
async fn native_request_merges_three_way_with_main_and_refuse_conflicts() {
    let native = native().await;
    native.seed_main().await;
    let clean = native
        .start_request(&owner(), "native-clean", "private")
        .await;
    let clean_id = clean["id"].as_str().unwrap().to_string();
    let clashing = native
        .start_request(&owner(), "native-clash", "private")
        .await;
    let clashing_id = clashing["id"].as_str().unwrap().to_string();
    let request_side = b"one\ntwo\nthree\nREQUEST\n".to_vec();
    let clash = b"ONE-REQUEST\ntwo\nthree\n".to_vec();
    native
        .revise(
            "private",
            &owner(),
            &clean_id,
            &revision(
                vec![upsert("/README.md", &request_side)],
                vec![upload(&request_side)],
            ),
        )
        .await;
    native
        .revise(
            "private",
            &owner(),
            &clashing_id,
            &revision(vec![upsert("/README.md", &clash)], vec![upload(&clash)]),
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
    let owned = native
        .start_request(&owner(), "owner-private", "private")
        .await;
    let owned_id = owned["id"].as_str().unwrap().to_string();
    let docs = b"docs\n".to_vec();
    let (status, _) = native
        .upload_revision(
            "public",
            &member(),
            &owned_id,
            &revision(vec![upsert("/docs/a.md", &docs)], vec![upload(&docs)]),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let public = native
        .start_request(&member(), "member-public", "public")
        .await;
    let public_id = public["id"].as_str().unwrap().to_string();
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
    let (status, _) = native
        .upload_revision(
            "public",
            &member(),
            &public_id,
            &NativeRequestRevisionRequest {
                base_zone_seqs: BTreeMap::from([(zone("public"), 9)]),
                ..revision(vec![upsert("/docs/a.md", &docs)], vec![upload(&docs)])
            },
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let revised = native
        .revise(
            "public",
            &member(),
            &public_id,
            &revision(vec![upsert("/docs/a.md", &docs)], vec![upload(&docs)]),
        )
        .await;
    assert_eq!(revised.changed_files, 1);
    let changes = native
        .json_ok("GET", &request_uri(&public_id, "/changes"), &member(), None)
        .await;
    assert_eq!(
        changes["comparison"]["files"][0]["path"], "docs/a.md",
        "{changes}"
    );
    let (status, _) = native
        .json(
            "GET",
            &format!(
                "{}?path=secret/key.txt",
                request_uri(
                    &public_id,
                    &format!("/changes/{}/file-diff", revised.revision_id)
                )
            ),
            &member(),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

fn changed_paths(changes: &Value) -> Vec<String> {
    let mut paths = changes["comparison"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    paths.sort_unstable();
    paths
}

#[tokio::test]
async fn native_stacked_requests_review_against_their_parent_and_retarget_on_merge() {
    let native = native().await;
    native.seed_main().await;
    let parent = native
        .start_request(&owner(), "native-parent", "private")
        .await;
    let parent_id = parent["id"].as_str().unwrap().to_string();
    let parent_doc = b"parent\n".to_vec();
    let parent_revision = native
        .revise(
            "private",
            &owner(),
            &parent_id,
            &revision(
                vec![upsert("/docs/parent.md", &parent_doc)],
                vec![upload(&parent_doc)],
            ),
        )
        .await;
    native
        .json_ok(
            "POST",
            &request_uri(&parent_id, "/submit"),
            &owner(),
            Some(json!({})),
        )
        .await;
    let uri = routes::repo_requests(TEST_REPO_OWNER, TEST_REPO_NAME);
    let child = native
        .json_ok(
            "POST",
            &uri,
            &owner(),
            Some(json!({
                "name": "native-child",
                "view": "private",
                "base": {
                    "kind": "request",
                    "request_id": parent_id,
                    "revision_id": parent_revision.revision_id,
                    "head_oid": parent_revision.head_oid,
                },
            })),
        )
        .await["request"]
        .clone();
    let child_id = child["id"].as_str().unwrap().to_string();
    let child_doc = b"child\n".to_vec();
    native
        .revise(
            "private",
            &owner(),
            &child_id,
            &revision(
                vec![
                    upsert("/docs/parent.md", &parent_doc),
                    upsert("/docs/child.md", &child_doc),
                ],
                vec![upload(&parent_doc), upload(&child_doc)],
            ),
        )
        .await;
    let changes = native
        .json_ok("GET", &request_uri(&child_id, "/changes"), &owner(), None)
        .await;
    assert_eq!(changed_paths(&changes), ["docs/child.md"], "{changes}");

    let (status, merged) = native
        .json("POST", &request_uri(&parent_id, "/merge"), &owner(), None)
        .await;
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
        .revise(
            "private",
            &owner(),
            &child_id,
            &revision(
                vec![upsert("/docs/child.md", &child_edit)],
                vec![upload(&child_edit)],
            ),
        )
        .await;
    let pushed = native
        .json_ok(
            "GET",
            &format!("{}?comparison=push", request_uri(&child_id, "/changes")),
            &owner(),
            None,
        )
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
    let request = native
        .start_request(&member(), "member-docs", "public")
        .await;
    let request_id = request["id"].as_str().unwrap().to_string();
    let readme = b"one\ntwo\nthree\nmember\n".to_vec();
    native
        .revise(
            "public",
            &member(),
            &request_id,
            &revision(vec![upsert("/README.md", &readme)], vec![upload(&readme)]),
        )
        .await;
    native
        .json_ok(
            "POST",
            &request_uri(&request_id, "/submit"),
            &member(),
            Some(json!({})),
        )
        .await;
    let listed = native
        .json_ok(
            "GET",
            &routes::repo_requests(TEST_REPO_OWNER, TEST_REPO_NAME),
            &member(),
            None,
        )
        .await;
    assert!(listed.to_string().contains("\"additions\":1"), "{listed}");
    let (status, merged) = native
        .json("POST", &request_uri(&request_id, "/merge"), &owner(), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(native.main_file("/README.md").await.unwrap(), readme);
    assert_eq!(native.main_file("/secret/key.txt").await.unwrap(), KEY);
}

#[tokio::test]
async fn native_request_auto_merge_lands_the_authorized_revision() {
    let native = native().await;
    native.seed_main().await;
    let request = native
        .start_request(&owner(), "native-auto", "private")
        .await;
    let request_id = request["id"].as_str().unwrap().to_string();
    let notes = b"auto merged\n".to_vec();
    let revised = native
        .revise(
            "private",
            &owner(),
            &request_id,
            &revision(vec![upsert("/docs/auto.md", &notes)], vec![upload(&notes)]),
        )
        .await;
    native
        .json_ok(
            "POST",
            &request_uri(&request_id, "/submit"),
            &owner(),
            Some(json!({})),
        )
        .await;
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
    use crate::{config::NativeHistoryWindow, vcs::compaction::prune_zone_history};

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
    let request = native
        .start_request(&owner(), "keeps-objects", "private")
        .await;
    let request_id = request["id"].as_str().unwrap().to_string();
    native
        .revise(
            "private",
            &owner(),
            &request_id,
            &revision(vec![upsert("/b.txt", &first)], Vec::new()),
        )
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
    let pruned = prune_zone_history(
        &native.state,
        TEST_REPO_ID,
        &zone("public"),
        NativeHistoryWindow {
            keep_seqs: 1,
            keep_seconds: -3600,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!((pruned.floor_seq, pruned.objects), (2, 0));
    native
        .revise(
            "private",
            &owner(),
            &request_id,
            &revision(vec![upsert("/b.txt", &first)], Vec::new()),
        )
        .await;
    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(native.main_file("/b.txt").await.unwrap(), first);
}

#[tokio::test]
async fn native_request_merges_refuse_revisions_pushed_under_an_older_visibility_policy() {
    let native = native().await;
    native.seed_main().await;
    let request = native.start_request(&owner(), "relabeled", "private").await;
    let request_id = request["id"].as_str().unwrap().to_string();
    let plan = b"launch plan\n".to_vec();
    native
        .revise(
            "private",
            &owner(),
            &request_id,
            &revision(vec![upsert("/plans/launch.md", &plan)], vec![upload(&plan)]),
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

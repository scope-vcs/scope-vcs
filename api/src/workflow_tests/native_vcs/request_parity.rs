use super::{
    requests::{README, request_uri, revision},
    *,
};
use crate::use_cases::request_discussion_mutation::first_valid_anchor;
use scope_domain::requests::{
    GitHubCommentPosition, GitHubCommentSubject, RequestDiffSide, github_comment_anchors,
};
use serde_json::{Value, json};

pub(super) fn repo_uri(suffix: &str) -> String {
    format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/{suffix}")
}

fn paths(files: &Value) -> Vec<String> {
    files
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect()
}

pub(super) fn delete(path: &str) -> DeltaOp {
    DeltaOp::Delete {
        path: ScopePath::parse(path).unwrap(),
    }
}

pub(super) fn anchor(revision_id: &str, path: &str, lines: Option<(&str, u32, u32)>) -> Value {
    json!({
        "revision_id": revision_id, "commit_oid": null, "path": path,
        "lines": lines.map(|(side, start_line, end_line)| {
            json!({"side": side, "start_line": start_line, "end_line": end_line})
        }),
    })
}

impl Native {
    pub(super) async fn files(&self, bearer: &str, query: &str) -> Vec<String> {
        paths(
            &self
                .json_ok("GET", &repo_uri(&format!("files?{query}")), bearer, None)
                .await,
        )
    }

    pub(super) async fn content(&self, bearer: &str, query: &str) -> (StatusCode, Value) {
        let uri = repo_uri(&format!("files/content?{query}"));
        self.json("GET", &uri, bearer, None).await
    }

    pub(super) async fn discuss(
        &self,
        bearer: &str,
        request_id: &str,
        id: &str,
        anchor: Value,
    ) -> StatusCode {
        let body = json!({"body_markdown": id, "client_discussion_id": id, "anchor": anchor});
        let uri = request_uri(request_id, "/timeline");
        self.json("POST", &uri, bearer, Some(body)).await.0
    }

    async fn anchors(&self, bearer: &str, request_id: &str) -> BTreeMap<String, Value> {
        let uri = request_uri(request_id, "/timeline");
        let timeline = self.json_ok("GET", &uri, bearer, None).await;
        timeline["discussions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|discussion| {
                let id = discussion["client_discussion_id"].as_str().unwrap();
                (id.to_string(), discussion["anchor"].clone())
            })
            .collect()
    }

    pub(super) async fn reopen(&self, request_id: &str) -> (StatusCode, Value) {
        let uri = request_uri(request_id, "/reopen");
        self.json("POST", &uri, &owner(), None).await
    }

    pub(super) async fn close(&self, request_id: &str) {
        self.json_ok("DELETE", &request_uri(request_id, ""), &owner(), None)
            .await;
    }

    pub(super) async fn push_public(&self, path: &str, bytes: &[u8]) {
        self.push(
            "public",
            &member(),
            &[upsert(path, bytes)],
            vec![upload(bytes)],
        )
        .await;
    }
}

#[tokio::test]
async fn native_request_files_compose_draft_and_stacked_trees_through_the_view() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let parent_id = native
        .start_request_id(&owner(), "browse-parent", "private")
        .await;
    let rotated = b"rotated key\n";
    let ops = vec![
        upsert("/docs/parent.md", b"parent\n"),
        upsert("/secret/key.txt", rotated),
        delete("/README.md"),
    ];
    let parent_revision = native
        .revise(
            "private",
            &owner_bearer,
            &parent_id,
            &revision(ops, vec![upload(b"parent\n"), upload(rotated)]),
        )
        .await;
    let draft = format!("request={parent_id}");
    assert_eq!(
        native.files(&owner(), &draft).await,
        ["/docs/parent.md", "/secret/key.txt"]
    );
    let (status, key) = native
        .content(&owner(), &format!("{draft}&path=secret/key.txt"))
        .await;
    assert_eq!(status, StatusCode::OK, "{key}");
    assert_eq!(key["content"]["text"], "rotated key\n");
    assert_eq!(key["label"], "private");
    let (status, deleted) = native
        .content(&owner(), &format!("{draft}&path=README.md"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{deleted}");
    assert_eq!(
        native
            .files(&owner(), &format!("{draft}&view=public"))
            .await,
        ["/docs/parent.md"]
    );
    let (status, hidden) = native
        .content(
            &owner(),
            &format!("{draft}&view=public&path=secret/key.txt"),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    assert!(!hidden.to_string().contains("rotated"), "{hidden}");
    let (status, outsider) = native
        .json("GET", &repo_uri(&format!("files?{draft}")), &member(), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{outsider}");
    assert_eq!(
        native.files(&owner(), "view=private").await,
        ["/README.md", "/secret/key.txt"]
    );

    native.submit(&owner(), &parent_id).await;
    let child_id = native
        .start_stacked(&parent_id, &parent_revision, "browse-child")
        .await;
    native
        .revise_files(
            ("private", &owner_bearer),
            &child_id,
            &[
                ("/docs/parent.md", b"parent\n"),
                ("/docs/child.md", b"child\n"),
            ],
        )
        .await;
    let stacked = format!("request={child_id}");
    assert_eq!(
        native.files(&owner(), &stacked).await,
        ["/docs/child.md", "/docs/parent.md", "/secret/key.txt"]
    );
    for (path, text) in [("docs/parent.md", "parent\n"), ("docs/child.md", "child\n")] {
        let (status, file) = native
            .content(&owner(), &format!("{stacked}&path={path}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{file}");
        assert_eq!(file["content"]["text"], text);
    }
}

#[tokio::test]
async fn native_request_files_and_anchors_follow_reclassified_visibility() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native.start_request_id(&member(), "plans", "public").await;
    let member_bearer = member();
    let revised = native
        .revise_files(
            ("public", &member_bearer),
            &request_id,
            &[("/plans/secret.md", b"plan\n"), ("/README.md", b"readme\n")],
        )
        .await;
    native.submit(&member(), &request_id).await;
    let query = format!("request={request_id}");
    assert_eq!(
        native.files(&member(), &query).await,
        ["/README.md", "/plans/secret.md"]
    );
    let plan = anchor(&revised.revision_id, "plans/secret.md", Some(("new", 1, 1)));
    assert_eq!(
        native.discuss(&member(), &request_id, "plan", plan).await,
        StatusCode::OK
    );
    assert_eq!(
        native.anchors(&member(), &request_id).await["plan"]["path"],
        "/plans/secret.md"
    );

    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;
    assert_eq!(native.files(&member(), &query).await, ["/README.md"]);
    let (status, body) = native
        .content(&member(), &format!("{query}&path=plans/secret.md"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!body.to_string().contains("plan\\n"), "{body}");
    let hidden = &native.anchors(&member(), &request_id).await["plan"];
    assert_eq!(hidden["path"], Value::Null, "{hidden}");
    assert_eq!(hidden["lines"], Value::Null, "{hidden}");
    let again = anchor(&revised.revision_id, "plans/secret.md", None);
    assert_eq!(
        native.discuss(&member(), &request_id, "again", again).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        native
            .files(&owner(), &format!("{query}&view=private"))
            .await,
        ["/README.md", "/plans/secret.md"]
    );
}

#[tokio::test]
async fn native_request_anchors_validate_project_and_import_from_github() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let request_id = native
        .start_request_id(&owner(), "anchors", "private")
        .await;
    let first = native
        .revise_files(
            author,
            &request_id,
            &[
                ("/notes.txt", b"a\nb\nc\nd\ne\n"),
                ("/doomed.txt", b"gone soon\n"),
            ],
        )
        .await;
    let at = |path: &str, lines| anchor(&first.revision_id, path, lines);
    for (id, rejected, status) in [
        (
            "past-end",
            at("notes.txt", Some(("new", 5, 6))),
            StatusCode::BAD_REQUEST,
        ),
        (
            "old-side",
            at("notes.txt", Some(("old", 1, 1))),
            StatusCode::BAD_REQUEST,
        ),
        ("unchanged", at("README.md", None), StatusCode::BAD_REQUEST),
        (
            "wrong-commit",
            json!({"revision_id": first.revision_id, "commit_oid": "a".repeat(40), "path": null, "lines": null}),
            StatusCode::NOT_FOUND,
        ),
    ] {
        assert_eq!(
            native.discuss(&owner(), &request_id, id, rejected).await,
            status,
            "{id}"
        );
    }
    let commit = json!({
        "revision_id": first.revision_id, "commit_oid": first.head_oid, "path": null, "lines": null,
    });
    for (id, accepted) in [
        ("kept", at("notes.txt", Some(("new", 2, 3)))),
        ("edited", at("notes.txt", Some(("new", 5, 5)))),
        ("deleted", at("doomed.txt", Some(("new", 1, 1)))),
        ("commit", commit),
    ] {
        assert_eq!(
            native.discuss(&owner(), &request_id, id, accepted).await,
            StatusCode::OK,
            "{id}"
        );
    }
    let second = native
        .revise_files(
            author,
            &request_id,
            &[("/notes.txt", b"new\nnew\na\nb\nc\nd\nE\n")],
        )
        .await;
    let anchors = native.anchors(&owner(), &request_id).await;
    assert_eq!(
        anchors["kept"]["latest"],
        json!({"kind": "mapped", "revision_id": second.revision_id, "start_line": 4, "end_line": 5})
    );
    for id in ["edited", "deleted"] {
        assert_eq!(
            anchors[id]["latest"],
            json!({"kind": "outdated", "revision_id": second.revision_id}),
            "{id}"
        );
    }
    assert_eq!(anchors["commit"]["commit_oid"], json!(first.head_oid));

    let repo = crate::repo_access::find_read_access(
        &native.state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        Some(&test_owner_id()),
    )
    .await
    .unwrap();
    let requests = native.state.metadata.requests();
    let request = requests.request_by_id(&request_id).await.unwrap().unwrap();
    let revisions = vec![
        requests
            .request_revision(&request_id, &second.revision_id)
            .await
            .unwrap()
            .unwrap(),
    ];
    let imported = |line: u32| GitHubCommentPosition {
        path: "notes.txt".into(),
        subject: GitHubCommentSubject::Line {
            side: RequestDiffSide::New,
            start_line: Some(line - 1),
            line: Some(line),
            original_start_line: None,
            original_line: None,
        },
        commit_oid: second.head_oid.clone(),
        original_commit_oid: second.head_oid.clone(),
    };
    let lined = first_valid_anchor(
        &native.state,
        &repo,
        &request,
        github_comment_anchors(&imported(7), &revisions),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(lined.lines.unwrap().range.end_line(), 7);
    let file_only = first_valid_anchor(
        &native.state,
        &repo,
        &request,
        github_comment_anchors(&imported(99), &revisions),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(file_only.path.unwrap().as_str(), "/notes.txt");
    assert!(file_only.lines.is_none());
}

#[tokio::test]
async fn native_closed_requests_reopen_with_pinned_objects_or_refuse_when_purged() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let kept = native.start_request_id(&owner(), "kept", "private").await;
    native
        .revise_files(author, &kept, &[("/docs/kept.md", README)])
        .await;
    let purged = native.start_request_id(&owner(), "purged", "private").await;
    native
        .revise_files(author, &purged, &[("/docs/purged.md", b"purged\n")])
        .await;
    for request_id in [&kept, &purged] {
        native.submit(&owner(), request_id).await;
        native.close(request_id).await;
    }
    native.push_public("/a.txt", b"one\n").await;
    native.push_public("/a.txt", b"two\n").await;
    native.prune_public().await;

    let (status, refused) = native.reopen(&purged).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused.to_string().contains("can no longer be read"),
        "{refused}"
    );
    let (status, reopened) = native.reopen(&kept).await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["request"]["state"], "Open", "{reopened}");

    native.push_public("/README.md", b"replaced\n").await;
    native.push_public("/README.md", b"replaced again\n").await;
    native.prune_public().await;
    let pinned = native
        .state
        .metadata
        .native_vcs()
        .stored_objects(TEST_REPO_ID, &[zone("public")], &[blob_id(README)], false)
        .await
        .unwrap();
    assert_eq!(
        pinned.len(),
        1,
        "the reopened request keeps its objects pinned"
    );
}

#[tokio::test]
async fn native_closed_stacked_requests_reopen_onto_their_landed_parent() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let parent_id = native
        .start_request_id(&owner(), "reopen-parent", "private")
        .await;
    let parent = native
        .revise_files(author, &parent_id, &[("/docs/parent.md", b"parent\n")])
        .await;
    native.submit(&owner(), &parent_id).await;
    let child_id = native
        .start_stacked(&parent_id, &parent, "reopen-child")
        .await;
    native
        .revise_files(
            author,
            &child_id,
            &[
                ("/docs/parent.md", b"parent\n"),
                ("/docs/child.md", b"child\n"),
            ],
        )
        .await;
    native.submit(&owner(), &child_id).await;
    native.close(&child_id).await;
    let (status, reopened) = native.reopen(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["request"]["change"]["base"]["kind"], "request");
    assert_eq!(
        native.files(&owner(), &format!("request={child_id}")).await,
        [
            "/README.md",
            "/docs/child.md",
            "/docs/parent.md",
            "/secret/key.txt"
        ]
    );

    native.close(&child_id).await;
    let (status, merged) = native.merge_request(&parent_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let (status, reopened) = native.reopen(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(
        reopened["request"]["change"]["base"]["kind"], "main",
        "{reopened}"
    );
    let (status, merged) = native.merge_request(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(
        native.main_file("/docs/child.md").await.unwrap(),
        b"child\n"
    );
    assert_eq!(
        native.main_file("/docs/parent.md").await.unwrap(),
        b"parent\n"
    );
}

use super::{super::repo_event_replay::StatementCounter, requests::request_uri, *};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;

impl Native {
    async fn counted_diff(
        &self,
        bearer: &str,
        (request_id, revision_id): (&str, &str),
        path: &str,
    ) -> (StatusCode, Value, usize) {
        let statements = Arc::new(AtomicUsize::new(0));
        let counting = tracing_subscriber::registry().with(StatementCounter(statements.clone()));
        let (status, body) = self
            .file_diff(bearer, request_id, revision_id, path)
            .with_subscriber(counting)
            .await;
        (status, body, statements.load(Ordering::Relaxed))
    }
}

#[tokio::test]
async fn one_file_of_a_request_opens_without_reading_the_others_or_telling_of_hidden_ones() {
    let native = native().await;
    let (reader, maintainer) = (member(), owner());
    let author = ("public", reader.as_str());
    native
        .push_files(
            author.0,
            author.1,
            &[("/docs/a.md", b"a\n"), ("/docs/b.md", b"b\n")],
        )
        .await;
    let request_id = native.start_request_id(&reader, "wide", "public").await;
    let edits: [(&str, &[u8]); 3] = [
        ("/docs/a.md", b"a edited\n"),
        ("/docs/b.md", b"b edited\n"),
        ("/plans/hidden.md", b"plan\n"),
    ];
    let first = native.revise_files(author, &request_id, &edits).await;
    native.submit(&reader, &request_id).await;
    let comment = json!({
        "client_discussion_id": "comment",
        "body_markdown": "why?",
        "anchor": {
            "revision_id": first.revision_id,
            "path": "docs/a.md",
            "lines": {"side": "new", "start_line": 1, "end_line": 1},
        },
    });
    let comments = request_uri(&request_id, "/timeline");
    native
        .json_ok("POST", &comments, &reader, Some(comment))
        .await;
    let mut moved = edits;
    moved[0].1 = b"a new first line\na edited\n";
    let latest = native.revise_files(author, &request_id, &moved).await;
    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;
    let target = (request_id.as_str(), latest.revision_id.as_str());

    let commit = format!(
        "/changes/{}/commits/{}/file-diff",
        target.1, latest.head_oid
    );
    let commit = format!("{}?path=docs/a.md", request_uri(&request_id, &commit));
    let (status, whole_commit) = native.json("GET", &commit, &reader, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{whole_commit}");
    native.json_ok("GET", &commit, &maintainer, None).await;

    native
        .sql(
            "UPDATE scope_vcs_path_versions SET object_id = 'unreadable' WHERE path = '/docs/b.md'",
        )
        .await;
    let (status, _) = native
        .file_diff(&reader, target.0, target.1, "docs/b.md")
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    for bearer in [&reader, &maintainer] {
        let (status, shown) = native
            .file_diff(bearer, target.0, target.1, "docs/a.md")
            .await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        assert_eq!(shown["old_content"]["text"], "a\n");
        assert_eq!(shown["new_content"]["text"], "a new first line\na edited\n");
        let page = native.json_ok("GET", &comments, bearer, None).await;
        let anchor = &page["discussions"][0]["anchor"];
        assert_eq!(anchor["path"], "/docs/a.md", "{page}");
        assert_eq!(anchor["latest"]["start_line"], 2, "{page}");
    }

    let hidden = native
        .counted_diff(&reader, target, "plans/hidden.md")
        .await;
    let missing = native
        .counted_diff(&reader, target, "plans/missing.md")
        .await;
    assert_eq!(hidden.0, StatusCode::NOT_FOUND);
    assert_eq!(hidden, missing);
    let (status, plan) = native
        .file_diff(&maintainer, target.0, target.1, "plans/hidden.md")
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
}

use super::{super::repo_event_replay::StatementCounter, requests::request_uri, *};
use scope_vcs::NativeRequestRevisionResponse;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;

impl Native {
    async fn comment(&self, bearer: &str, request_id: &str, name: &str, anchor: Value) {
        let body = json!({"client_discussion_id": name, "body_markdown": name, "anchor": anchor});
        let uri = request_uri(request_id, "/timeline");
        self.json_ok("POST", &uri, bearer, Some(body)).await;
    }

    async fn places(&self, bearer: &str, request_id: &str) -> BTreeMap<String, Value> {
        let uri = request_uri(request_id, "/timeline?limit=100");
        let page = self.json_ok("GET", &uri, bearer, None).await;
        let discussions = page["discussions"].as_array().unwrap();
        discussions
            .iter()
            .map(|discussion| {
                let anchor = &discussion["anchor"];
                let place = json!([
                    anchor["commit_oid"].is_string(),
                    anchor["path"],
                    anchor["latest"]["start_line"],
                ]);
                let name = discussion["body_markdown"].as_str().unwrap();
                (name.to_string(), place)
            })
            .collect()
    }

    async fn counted_places(
        &self,
        bearer: &str,
        request_id: &str,
    ) -> (BTreeMap<String, Value>, usize) {
        let statements = Arc::new(AtomicUsize::new(0));
        let counting = tracing_subscriber::registry().with(StatementCounter(statements.clone()));
        let read = self.places(bearer, request_id);
        let places = read.with_subscriber(counting).await;
        (places, statements.load(Ordering::Relaxed))
    }
}

fn on_line(round: &NativeRequestRevisionResponse, path: &str) -> Value {
    json!({
        "revision_id": round.revision_id,
        "path": path,
        "lines": {"side": "new", "start_line": 1, "end_line": 1},
    })
}

fn on_commit(round: &NativeRequestRevisionResponse, path: Option<&str>) -> Value {
    json!({"revision_id": round.revision_id, "commit_oid": round.head_oid, "path": path})
}

fn hidden() -> Value {
    json!([false, null, null])
}

#[tokio::test]
async fn comments_on_many_rounds_are_placed_in_the_same_number_of_statements() {
    let native = native().await;
    native.seed_main().await;
    let (reader, maintainer) = (member(), owner());
    let wide = native.start_request_id(&reader, "wide", "public").await;
    let mixed = native
        .start_request_id(&maintainer, "mixed", "private")
        .await;
    let mut costs = Vec::new();
    for round in 0..9 {
        let above = "above\n".repeat(round);
        let main = format!("{above}starting\nmain {round}\n");
        native.push_public("/docs/a.md", main.as_bytes()).await;
        let text = format!("{above}kept\nround {round}\n");
        let edited = |other| [("/docs/a.md", text.as_bytes()), (other, text.as_bytes())];
        for (view, author, id, other) in [
            ("public", &reader, &wide, "/docs/without-comments.md"),
            ("private", &maintainer, &mixed, "/secret/key.txt"),
        ] {
            let revised = native
                .revise_files((view, author), id, &edited(other))
                .await;
            if round == 0 {
                native.submit(author, id).await;
            }
            for side in ["old", "new"] {
                let mut line = on_line(&revised, "docs/a.md");
                line["lines"] =
                    json!({"side": side, "start_line": round + 1, "end_line": round + 1});
                native
                    .comment(author, id, &format!("{side} {round}"), line)
                    .await;
            }
            let (commit, name) = (on_commit(&revised, None), format!("commit {round}"));
            native.comment(author, id, &name, commit).await;
        }
        if round == 2 || round == 8 {
            let mut statements = Vec::new();
            for (bearer, id) in [
                (&reader, &wide),
                (&maintainer, &wide),
                (&maintainer, &mixed),
            ] {
                let (places, count) = native.counted_places(bearer, id).await;
                for older in 0..round {
                    let line = json!([false, "/docs/a.md", round + 1]);
                    assert_eq!(places[&format!("old {older}")], line, "{places:?}");
                    assert_eq!(places[&format!("new {older}")], line, "{places:?}");
                    let commit = &places[&format!("commit {older}")];
                    assert_eq!(*commit, json!([true, null, null]));
                }
                statements.push(count);
            }
            costs.push(statements);
        }
    }
    assert_eq!(costs[0], costs[1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn comment_places_on_many_rounds_never_leak_and_fail_one_round_at_a_time() {
    let native = native().await;
    native.seed_main().await;
    let (reader, maintainer) = (member(), owner());
    let author = ("public", reader.as_str());
    let request_id = native.start_request_id(&reader, "mixed", "public").await;
    let rounds: [&[(&str, &[u8])]; 5] = [
        &[("/docs/a.md", b"first\n")],
        &[("/docs/a.md", b"first\n"), ("/plans/b.md", b"plan\n")],
        &[("/docs/a.md", b"broken\nfirst\n")],
        &[("/docs/a.md", b"first\n"), ("/docs/c.md", b"c\n")],
        &[("/docs/a.md", b"newest\nfirst\n"), ("/docs/c.md", b"c\n")],
    ];
    let mut revised = Vec::new();
    for files in rounds {
        revised.push(native.revise_files(author, &request_id, files).await);
    }
    native.submit(&reader, &request_id).await;
    for (name, anchor) in [
        ("healthy", on_line(&revised[0], "docs/a.md")),
        ("beside", on_line(&revised[1], "docs/a.md")),
        ("plan", on_line(&revised[1], "plans/b.md")),
        ("mixed commit", on_commit(&revised[1], None)),
        ("mixed file", on_commit(&revised[1], Some("docs/a.md"))),
        ("broken", on_line(&revised[2], "docs/a.md")),
        ("broken commit", on_commit(&revised[2], None)),
        ("later", on_line(&revised[3], "docs/c.md")),
        ("later commit", on_commit(&revised[3], None)),
    ] {
        native.comment(&reader, &request_id, name, anchor).await;
    }
    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;

    let expect = |changes: &[(&str, Value)]| {
        let mut places = BTreeMap::from([
            ("healthy", json!([false, "/docs/a.md", 2])),
            ("beside", json!([false, "/docs/a.md", 2])),
            ("plan", json!([false, "/plans/b.md", null])),
            ("mixed commit", json!([true, null, null])),
            ("mixed file", json!([true, "/docs/a.md", null])),
            ("broken", json!([false, "/docs/a.md", null])),
            ("broken commit", json!([true, null, null])),
            ("later", json!([false, "/docs/c.md", 1])),
            ("later commit", json!([true, null, null])),
        ]);
        places.extend(changes.iter().cloned());
        let named = places.into_iter();
        BTreeMap::from_iter(named.map(|(name, place)| (name.to_string(), place)))
    };
    let withheld = [
        ("plan", hidden()),
        ("mixed commit", hidden()),
        ("mixed file", hidden()),
    ];
    let limited = |more: &[(&'static str, Value)]| expect(&[&withheld, more].concat());
    assert_eq!(native.places(&maintainer, &request_id).await, expect(&[]));
    assert_eq!(native.places(&reader, &request_id).await, limited(&[]));

    let unreadable_text = format!(
        "UPDATE scope_vcs_objects SET inline_bytes = inline_bytes || '\\x00'::bytea WHERE object_id = '{}'",
        blob_id(b"broken\nfirst\n").to_hex()
    );
    native.sql(&unreadable_text).await;
    let broken = [("broken", hidden())];
    assert_eq!(
        native.places(&maintainer, &request_id).await,
        expect(&broken)
    );
    assert_eq!(native.places(&reader, &request_id).await, limited(&broken));

    let unreadable_round = format!(
        "UPDATE scope_vcs_request_revisions SET ops_json = '\"unreadable\"' WHERE revision_id = '{}'",
        revised[2].revision_id
    );
    native.sql(&unreadable_round).await;
    assert_eq!(
        native.places(&maintainer, &request_id).await,
        expect(&broken)
    );
    let broken = [("broken", hidden()), ("broken commit", hidden())];
    assert_eq!(native.places(&reader, &request_id).await, limited(&broken));

    let hide = {
        let native = native.clone();
        let rules = [
            ("/secret/**", "private"),
            ("/plans/**", "private"),
            ("/docs/a.md", "private"),
        ];
        Box::pin(async move { native.set_rules(&rules).await })
            as futures_util::future::BoxFuture<'static, ()>
    };
    let raced = crate::vcs::AFTER_ANCHOR_READS
        .scope(
            std::cell::Cell::new(Some(hide)),
            native.places(&reader, &request_id),
        )
        .await;
    assert!(raced.values().all(|place| *place == hidden()), "{raced:?}");
    let settled = native.places(&reader, &request_id).await;
    assert_eq!(settled["healthy"], hidden());
    assert_eq!(settled["later"], json!([false, "/docs/c.md", 1]));
}

use super::requests::{request_uri, revision};
use super::*;
use serde_json::{Value, json};
use std::sync::Arc;
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::fmt::format::FmtSpan;

const PATHS: [&str; 5] = [
    "README.md",
    "docs/a.md",
    "docs/b.md",
    "plans/a.md",
    "plans/b.md",
];

async fn database_reads(native: &Native, request_id: &str, query: &str) -> Vec<String> {
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_span_events(FmtSpan::NEW)
        .with_writer(Arc::new(log.reopen().unwrap()))
        .finish();
    native
        .changes(&member(), request_id, query)
        .with_subscriber(subscriber)
        .await;
    let log = std::fs::read_to_string(log.path()).unwrap();
    log.lines()
        .filter_map(|line| line.strip_suffix(": new"))
        .filter_map(|line| line.rsplit_once("db.operation.name=\"")?.1.split_once('"'))
        .map(|(operation, _)| operation.to_string())
        .collect()
}

#[tokio::test]
async fn native_request_listings_match_single_file_reads_for_every_revision_and_reader() {
    let native = native().await;
    native.seed_main().await;
    let bearer = member();
    let author = ("public", bearer.as_str());
    native.push_public("/docs/a.md", b"main a\n").await;
    native.push_public("/plans/a.md", b"main plan\n").await;
    let request_id = native.start_request_id(&bearer, "mixed", "public").await;
    let mixed: &[(&str, &[u8])] = &[("/docs/a.md", b"one\n"), ("/plans/a.md", b"one\n")];
    let mut revisions = vec![native.revise_files(author, &request_id, mixed).await];
    native.push_public("/docs/a.md", b"moved main a\n").await;
    let plans: &[(&str, &[u8])] = &[("/plans/b.md", b"hidden later\n")];
    revisions.push(native.revise_files(author, &request_id, plans).await);
    native.push_public("/README.md", b"moved readme\n").await;
    let ops = vec![
        DeltaOp::Delete {
            path: ScopePath::parse("/README.md").unwrap(),
        },
        upsert("/docs/a.md", b"moved main a\n"),
        upsert("/docs/b.md", b"three\n"),
        upsert("/plans/a.md", b"three\n"),
    ];
    let uploads = vec![upload(b"moved main a\n"), upload(b"three\n")];
    let third = revision(ops, uploads);
    revisions.push(native.revise("public", &bearer, &request_id, &third).await);
    native.submit(&bearer, &request_id).await;
    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;

    let expected = [(owner(), [2, 1, 3]), (member(), [1, 0, 2])];
    for (reader, counts) in expected {
        let all = native.changes(&reader, &request_id, "").await;
        for (index, revised) in revisions.iter().enumerate() {
            let listed = &all["revisions"][index];
            assert_eq!(listed["id"], json!(revised.revision_id));
            let files = match listed["commits"].get(0) {
                Some(commit) => commit["files"].as_array().unwrap().as_slice(),
                None => &[],
            };
            assert_eq!(files.len(), counts[index], "{listed}");
            for path in PATHS {
                let (status, diff) = native
                    .file_diff(&reader, &request_id, &revised.revision_id, path)
                    .await;
                let Some(file) = files.iter().find(|file| file["path"] == path) else {
                    assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {diff}");
                    continue;
                };
                assert_eq!(status, StatusCode::OK, "{path}: {diff}");
                assert_eq!(file["kind"], diff["kind"], "{path}");
                for (oid, content) in [("old_oid", "old_content"), ("new_oid", "new_content")] {
                    let stored = diff[content]["text"]
                        .as_str()
                        .map(|text| blob_id(text.as_bytes()));
                    let stored = stored.map_or(Value::Null, |id| json!(id.to_hex()));
                    assert_eq!(file[oid], stored, "{path}");
                }
            }
        }
    }
    let ids = revisions
        .iter()
        .map(|revised| revised.revision_id.clone())
        .collect::<Vec<_>>();
    let forget = format!(
        "DELETE FROM scope_vcs_request_revisions WHERE revision_id = '{}'",
        ids[1]
    );
    let metadata = &native.state.metadata;
    let before = native.changes(&owner(), &request_id, "").await;
    metadata.admin().execute_for_tests(&forget).await.unwrap();
    let after = native.changes(&owner(), &request_id, "").await;
    assert_eq!(after["revisions"][1]["inspection"], "Unavailable");
    assert_eq!(after["revisions"][0], before["revisions"][0]);
    assert_eq!(after["revisions"][2], before["revisions"][2]);

    let store = metadata.native_vcs();
    let page = store
        .request_revision_page(&request_id, &ids, 1)
        .await
        .unwrap();
    assert_eq!((page.covered, page.revisions.len()), (1, 1));
    let page = store
        .request_revision_page(&request_id, &ids[1..], 1)
        .await
        .unwrap();
    assert_eq!(page.covered, 2);
    assert!(page.revisions.contains_key(&ids[2]));

    let uri = request_uri(&request_id, "/changes?files=selected");
    let first_version = "path = '/docs/a.md' AND zone_seq =
        (SELECT min(zone_seq) FROM scope_vcs_path_versions WHERE path = '/docs/a.md')";
    let set_object = |object: &str| {
        format!("UPDATE scope_vcs_path_versions SET object_id = {object} WHERE {first_version}")
    };
    native.sql(&set_object("object_id || '-damaged'")).await;
    let (status, damaged) = native.json("GET", &uri, &member(), None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{damaged}");
    native
        .sql(&set_object("split_part(object_id, '-', 1)"))
        .await;

    native.push_public("/docs/a.md", b"newest\n").await;
    native.prune_public().await;
    let (status, pruned) = native.json("GET", &uri, &member(), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{pruned}");
    assert_eq!(
        pruned["message"],
        "zone public history this request is based on was pruned; push a new revision"
    );
}

#[tokio::test]
async fn native_request_listings_read_the_database_equally_often_for_any_revision_count() {
    let native = native().await;
    native.seed_main().await;
    let bearer = member();
    let request_id = native.start_request_id(&bearer, "many", "public").await;
    let mut reads = Vec::new();
    for round in 0..6 {
        let main = format!("main {round}\n");
        native.push_public("/docs/a.md", main.as_bytes()).await;
        let text = format!("round {round}\n");
        let files: &[(&str, &[u8])] = &[("/docs/a.md", text.as_bytes())];
        native
            .revise_files(("public", &bearer), &request_id, files)
            .await;
        if round % 5 == 0 {
            reads.push([
                database_reads(&native, &request_id, "").await,
                database_reads(&native, &request_id, "?files=selected").await,
            ]);
        }
    }
    assert!(reads[0][0].contains(&"native_vcs_request_revision_page".to_string()));
    assert_eq!(reads[0], reads[1]);
}

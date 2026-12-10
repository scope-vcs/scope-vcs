use super::requests::{request_uri, revision};
use super::*;
use serde_json::{Value, json};

fn repo_uri(suffix: &str) -> String {
    format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/{suffix}")
}

fn wire_bytes(value: &Value) -> usize {
    serde_json::to_vec(value).unwrap().len()
}

fn numbered_lines(count: usize) -> Vec<u8> {
    (1..=count)
        .map(|line| format!("export const value{line} = {line};\n"))
        .collect::<String>()
        .into_bytes()
}

#[tokio::test]
async fn native_request_changes_list_files_for_only_the_selected_revision_on_request() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&member(), "many-revisions", "public")
        .await;
    let author = ("public", member());
    let author = (author.0, author.1.as_str());
    native
        .revise_files(
            author,
            &request_id,
            &[("/plans/only.md", b"hidden later\n")],
        )
        .await;
    let mut revisions = Vec::new();
    for round in 0..24 {
        let contents = (0..40)
            .map(|file| {
                let path = format!("/docs/file-{file:02}.md");
                let text = format!("round {round} of file {file}\n").into_bytes();
                (path, text)
            })
            .collect::<Vec<_>>();
        let files = contents
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_slice()))
            .collect::<Vec<_>>();
        revisions.push(native.revise_files(author, &request_id, &files).await);
    }
    native.submit(&member(), &request_id).await;
    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;

    let earlier = &revisions[10];
    for (reader, query) in [
        ("member", String::new()),
        ("owner", String::new()),
        ("member", format!("?revision={}", earlier.revision_id)),
        (
            "member",
            format!(
                "?revision={}&commit={}",
                earlier.revision_id, earlier.head_oid
            ),
        ),
        (
            "member",
            format!("?revision={}&comparison=push", earlier.revision_id),
        ),
    ] {
        let bearer = if reader == "owner" { owner() } else { member() };
        let joiner = if query.is_empty() { "?" } else { "&" };
        let all = native.changes(&bearer, &request_id, &query).await;
        let explicit_all = native
            .changes(&bearer, &request_id, &format!("{query}{joiner}files=all"))
            .await;
        assert_eq!(all, explicit_all, "{query}");
        let selected = native
            .changes(
                &bearer,
                &request_id,
                &format!("{query}{joiner}files=selected"),
            )
            .await;
        let review_revision = all["review_revision_id"].clone();
        assert_eq!(selected["review_revision_id"], review_revision, "{query}");
        assert_eq!(selected["comparison"], all["comparison"], "{query}");

        let mut expected = all.clone();
        let mut trimmed_revisions = 0;
        for listed in expected["revisions"].as_array_mut().unwrap() {
            if listed["id"] == review_revision {
                assert!(!listed["commits"][0]["files"].as_array().unwrap().is_empty());
                continue;
            }
            for commit in listed["commits"].as_array_mut().unwrap() {
                assert!(commit["change_count"].as_u64().unwrap() > 0);
                commit["files"] = json!([]);
                trimmed_revisions += 1;
            }
        }
        assert_eq!(selected, expected, "{query}");
        let listed_count = all["revisions"].as_array().unwrap().len();
        let hidden = all["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|listed| listed["commits"] == json!([]))
            .count();
        assert_eq!(trimmed_revisions, listed_count - 1 - hidden, "{query}");
        if query.is_empty() {
            assert_eq!(listed_count, 25);
            if reader == "member" {
                assert_eq!(
                    hidden, 1,
                    "the plans-only revision is hidden from the member"
                );
            }
        }
        assert!(listed_count >= 10, "{query}: {listed_count}");

        let (all_bytes, selected_bytes) = (wire_bytes(&all), wire_bytes(&selected));
        assert!(
            selected_bytes * 5 < all_bytes,
            "{selected_bytes} vs {all_bytes}"
        );
    }

    let (status, body) = native
        .json(
            "GET",
            &format!("{}?files=some", request_uri(&request_id, "/changes")),
            &member(),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn native_request_file_diffs_return_unified_hunks_on_request() {
    let native = native().await;
    native.seed_main().await;
    let big = numbered_lines(2_400);
    native
        .push(
            "public",
            &member(),
            &[upsert("/docs/big.ts", &big)],
            vec![upload(&big)],
        )
        .await;
    let request_id = native.start_request_id(&member(), "hunks", "public").await;
    let edited = String::from_utf8(big.clone())
        .unwrap()
        .replace(
            "export const value1200 = 1200;\n",
            "export const value1200 = 0;\n",
        )
        .into_bytes();
    let binary = b"\xff\xfe\x00binary".to_vec();
    let added = b"first\nsecond".to_vec();
    let ops = vec![
        upsert("/docs/big.ts", &edited),
        upsert("/docs/added.txt", &added),
        upsert("/docs/empty.txt", b""),
        upsert("/docs/blob.bin", &binary),
        DeltaOp::Delete {
            path: ScopePath::parse("/README.md").unwrap(),
        },
    ];
    let uploads = vec![
        upload(&edited),
        upload(&added),
        upload(b""),
        upload(&binary),
    ];
    let revised = native
        .revise("public", &member(), &request_id, &revision(ops, uploads))
        .await;
    let revision_diff = request_uri(
        &request_id,
        &format!("/changes/{}/file-diff", revised.revision_id),
    );
    let commit_diff = request_uri(
        &request_id,
        &format!(
            "/changes/{}/commits/{}/file-diff",
            revised.revision_id, revised.head_oid
        ),
    );
    let read = |base: String, query: String| {
        let native = &native;
        async move {
            native
                .json_ok("GET", &format!("{base}?{query}"), &member(), None)
                .await
        }
    };

    for base in [revision_diff.clone(), commit_diff] {
        let full = read(base.clone(), "path=docs/big.ts".into()).await;
        let explicit_full = read(base.clone(), "path=docs/big.ts&format=full".into()).await;
        assert_eq!(full, explicit_full);
        assert_eq!(full["patch"], Value::Null);
        let hunks = read(base.clone(), "path=docs/big.ts&format=hunks".into()).await;
        for field in ["path", "old_path", "kind", "old_mode", "new_mode"] {
            assert_eq!(hunks[field], full[field], "{field}");
        }
        assert_eq!(hunks["old_content"], Value::Null);
        assert_eq!(hunks["new_content"], Value::Null);
        let context = (1196..=1204)
            .map(|line| {
                if line == 1200 {
                    "-export const value1200 = 1200;\n+export const value1200 = 0;\n".to_string()
                } else {
                    format!(" export const value{line} = {line};\n")
                }
            })
            .collect::<String>();
        assert_eq!(
            hunks["patch"]["unified"],
            format!("--- a/docs/big.ts\n+++ b/docs/big.ts\n@@ -1196,9 +1196,9 @@\n{context}")
        );
        assert_eq!(
            hunks["patch"]["old_text"],
            json!({"bytes": big.len(), "lines": 2400, "max_line_bytes": 30})
        );
        assert_eq!(
            hunks["patch"]["new_text"],
            json!({"bytes": edited.len(), "lines": 2400, "max_line_bytes": 30})
        );
        let (full_bytes, hunk_bytes) = (wire_bytes(&full), wire_bytes(&hunks));
        assert!(hunk_bytes * 50 < full_bytes, "{hunk_bytes} vs {full_bytes}");

        let added = read(base.clone(), "path=docs/added.txt&format=hunks".into()).await;
        assert_eq!(added["kind"], "Added");
        assert_eq!(
            added["patch"]["unified"],
            "--- /dev/null\n+++ b/docs/added.txt\n@@ -0,0 +1,2 @@\n+first\n+second\n\\ No newline at end of file\n"
        );
        assert_eq!(
            added["patch"]["old_text"],
            json!({"bytes": 0, "lines": 0, "max_line_bytes": 0})
        );

        let empty = read(base.clone(), "path=docs/empty.txt&format=hunks".into()).await;
        assert_eq!(
            empty["patch"]["unified"],
            "--- /dev/null\n+++ b/docs/empty.txt\n"
        );
        assert_eq!(
            empty["patch"]["new_text"],
            json!({"bytes": 0, "lines": 0, "max_line_bytes": 0})
        );

        let deleted = read(base.clone(), "path=README.md&format=hunks".into()).await;
        assert_eq!(deleted["kind"], "Deleted");
        assert_eq!(
            deleted["patch"]["unified"],
            "--- a/README.md\n+++ /dev/null\n@@ -1,3 +0,0 @@\n-one\n-two\n-three\n"
        );

        let binary_full = read(base.clone(), "path=docs/blob.bin".into()).await;
        let binary_hunks = read(base.clone(), "path=docs/blob.bin&format=hunks".into()).await;
        assert_eq!(binary_hunks, binary_full);
        assert_eq!(binary_hunks["new_content"]["kind"], "binary");
        assert_eq!(binary_hunks["patch"], Value::Null);
    }

    let (status, body) = native
        .json(
            "GET",
            &format!("{revision_diff}?path=docs/big.ts&format=lines"),
            &member(),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = native
        .json(
            "GET",
            &format!("{revision_diff}?path=secret/key.txt&format=hunks"),
            &member(),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn native_history_file_diffs_return_unified_hunks_inside_the_view() {
    let native = native().await;
    native.seed_main().await;
    let rotated = b"rotated private key\n";
    let pushed = native
        .push(
            "private",
            &owner(),
            &[
                upsert("/README.md", b"one\n2\nthree\n"),
                upsert("/secret/key.txt", rotated),
            ],
            vec![upload(b"one\n2\nthree\n"), upload(rotated)],
        )
        .await;
    let entry = pushed.change_id.to_hex();
    let diff = |query: &str, bearer: String| {
        let uri = repo_uri(&format!("history/{entry}/file-diff?{query}"));
        let native = &native;
        async move { native.json("GET", &uri, &bearer, None).await }
    };
    let (status, hunks) = diff("path=README.md&format=hunks", member()).await;
    assert_eq!(status, StatusCode::OK, "{hunks}");
    assert_eq!(
        hunks["patch"]["unified"],
        "--- a/README.md\n+++ b/README.md\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n"
    );
    assert_eq!(hunks["old_content"], Value::Null);
    let (status, _) = diff("path=secret/key.txt&format=hunks", member()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, private) = diff("path=secret/key.txt&format=hunks&view=private", owner()).await;
    assert_eq!(status, StatusCode::OK, "{private}");
    assert_eq!(
        private["patch"]["unified"],
        "--- a/secret/key.txt\n+++ b/secret/key.txt\n@@ -1,1 +1,1 @@\n-private key material\n+rotated private key\n"
    );
}

use super::requests::{paths, repo_uri};
use super::*;
use serde_json::Value;

const README: &[u8] = b"# public readme\n";
const LANDING: &[u8] = b"<h1>landing</h1>\n";
const LIB: &[u8] = b"pub fn public() {}\n";
const KEY: &[u8] = b"private key material\n";

impl Native {
    async fn get_json(&self, uri: &str, bearer: Option<&str>) -> (StatusCode, Value) {
        let (status, bytes) = self.call("GET", uri, bearer, None).await;
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    async fn read_ok(&self, uri: &str, bearer: Option<&str>) -> Value {
        let (status, body) = self.get_json(uri, bearer).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }

    async fn seed_web_files(&self) {
        self.push_files(
            "private",
            &owner(),
            &[
                ("/README.md", README),
                ("/README.html", LANDING),
                ("/src/lib.rs", LIB),
                ("/secret/key.txt", KEY),
            ],
        )
        .await;
    }
}

fn entry_ids(page: &Value) -> Vec<String> {
    page["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn native_web_reads_serve_each_view_only_its_zones() {
    let native = native().await;
    native.seed_web_files().await;

    let full = native
        .read_ok(&repo_uri("files?view=private"), Some(&owner()))
        .await;
    assert_eq!(
        paths(&full),
        [
            "/README.html",
            "/README.md",
            "/secret/key.txt",
            "/src/lib.rs"
        ]
    );
    let key = full
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "/secret/key.txt")
        .unwrap();
    assert_eq!(key["label"], "private");
    assert_eq!(key["oid"], blob_id(KEY).to_hex());

    for bearer in [Some(member()), None] {
        let public = native.read_ok(&repo_uri("files"), bearer.as_deref()).await;
        assert_eq!(
            paths(&public),
            ["/README.html", "/README.md", "/src/lib.rs"]
        );
        let content = native
            .read_ok(
                &repo_uri("files/content?path=src/lib.rs"),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(content["content"]["text"], "pub fn public() {}\n");
        assert_eq!(content["label"], "public");
        let landing = native
            .read_ok(
                &repo_uri("files/content?path=README.html"),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(landing["path"], "/README.html");
        assert_eq!(landing["content"]["text"], "<h1>landing</h1>\n");
        let (status, body) = native
            .get_json(
                &repo_uri("files/content?path=secret/key.txt"),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(!body.to_string().contains("private key material"));
        let languages = native
            .read_ok(&repo_uri("languages"), bearer.as_deref())
            .await;
        assert!(languages.to_string().contains("Rust"), "{languages}");
    }

    let (status, _) = native
        .get_json(&repo_uri("files?view=private"), Some(&member()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = native.get_json(&repo_uri("files?view=private"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let secret = native
        .read_ok(
            &repo_uri("files/content?path=secret/key.txt"),
            Some(&owner()),
        )
        .await;
    assert_eq!(secret["content"]["text"], "private key material\n");
    assert_eq!(secret["label"], "private");
}

#[tokio::test]
async fn native_history_hides_changes_and_files_outside_the_view() {
    let native = native().await;
    let first = native
        .push_files(
            "private",
            &owner(),
            &[("/README.md", README), ("/secret/key.txt", KEY)],
        )
        .await;
    let rotated = b"rotated private key\n";
    let hidden = native
        .push_files("private", &owner(), &[("/secret/key.txt", rotated)])
        .await;
    let edited = b"# edited public readme\n";
    let last = native
        .push_files("public", &member(), &[("/README.md", edited)])
        .await;

    let full = native
        .read_ok(&repo_uri("history?view=private"), Some(&owner()))
        .await;
    assert_eq!(
        entry_ids(&full),
        [
            last.change_id.to_hex(),
            hidden.change_id.to_hex(),
            first.change_id.to_hex()
        ]
    );
    assert_eq!(full["head_oid"], last.change_id.to_hex());
    assert_eq!(full["entries"][2]["file_change_count"], 2);
    assert_eq!(full["entries"][0]["author"], "native-member");

    for bearer in [Some(member()), None] {
        let public = native
            .read_ok(&repo_uri("history"), bearer.as_deref())
            .await;
        assert_eq!(
            entry_ids(&public),
            [last.change_id.to_hex(), first.change_id.to_hex()]
        );
        assert_eq!(public["entries"][1]["file_change_count"], 1);
        assert_eq!(public["head_oid"], last.change_id.to_hex());
        assert!(!public.to_string().contains("secret"));

        let (status, body) = native
            .get_json(
                &repo_uri(&format!("history/{}", hidden.change_id.to_hex())),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

        let entry = native
            .read_ok(
                &repo_uri(&format!("history/{}", first.change_id.to_hex())),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(entry["newer_source_id"], last.change_id.to_hex());
        assert_eq!(entry["older_source_id"], Value::Null);
        assert_eq!(entry["files"].as_array().unwrap().len(), 1);
        assert_eq!(entry["files"][0]["path"], "/README.md");
        assert_eq!(entry["files"][0]["kind"], "Added");
        assert!(!entry.to_string().contains("secret"));

        let (status, _) = native
            .get_json(
                &repo_uri(&format!(
                    "history/{}/file-diff?path=secret/key.txt",
                    first.change_id.to_hex()
                )),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let diff = native
            .read_ok(
                &repo_uri(&format!(
                    "history/{}/file-diff?path=README.md",
                    last.change_id.to_hex()
                )),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(diff["kind"], "Modified");
        assert_eq!(diff["old_content"]["text"], "# public readme\n");
        assert_eq!(diff["new_content"]["text"], "# edited public readme\n");
    }

    let entry = native
        .read_ok(
            &repo_uri(&format!(
                "history/{}?view=private",
                hidden.change_id.to_hex()
            )),
            Some(&owner()),
        )
        .await;
    assert_eq!(entry["files"][0]["path"], "/secret/key.txt");
    assert_eq!(entry["files"][0]["kind"], "Modified");
    assert_eq!(entry["files"][0]["label"], "private");
    let diff = native
        .read_ok(
            &repo_uri(&format!(
                "history/{}/file-diff?path=secret/key.txt&view=private",
                hidden.change_id.to_hex()
            )),
            Some(&owner()),
        )
        .await;
    assert_eq!(diff["old_content"]["text"], "private key material\n");
    assert_eq!(diff["new_content"]["text"], "rotated private key\n");

    let at = |change: &ApplyResponse, path: &str| {
        let update = change.change_id.to_hex();
        repo_uri(&format!("files/content?update={update}&path={path}"))
    };
    for (change, path, text) in [
        (&first, "secret/key.txt", "private key material\n"),
        (&hidden, "secret/key.txt", "rotated private key\n"),
        (&last, "secret/key.txt", "rotated private key\n"),
        (&hidden, "README.md", "# public readme\n"),
        (&last, "README.md", "# edited public readme\n"),
    ] {
        let file = native.read_ok(&at(change, path), Some(&owner())).await;
        assert_eq!(file["content"]["text"], text, "{path}");
    }
    for bearer in [Some(member()), None] {
        let file = native
            .read_ok(&at(&first, "README.md"), bearer.as_deref())
            .await;
        assert_eq!(file["content"]["text"], "# public readme\n");
        for (change, path) in [
            (&first, "secret/key.txt"),
            (&last, "secret/key.txt"),
            (&hidden, "README.md"),
        ] {
            let (status, body) = native.get_json(&at(change, path), bearer.as_deref()).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        }
    }
}

#[tokio::test]
async fn native_public_repository_is_listed_and_summarized_for_anonymous_readers() {
    let native = native().await;
    let (status, _) = native
        .get_json(
            &format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    native.seed_web_files().await;
    let summary = native
        .read_ok(
            &format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
            None,
        )
        .await;
    assert_eq!(summary["id"], TEST_REPO_ID);
    let profile = native
        .read_ok(&format!("/v1/users/{TEST_REPO_OWNER}/repos"), None)
        .await;
    assert_eq!(profile["repositories"][0]["id"], TEST_REPO_ID, "{profile}");
}

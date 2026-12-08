use super::*;
use scope_vcs::ChangeId;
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
        self.push(
            "private",
            &owner(),
            &[
                upsert("/README.md", README),
                upsert("/README.html", LANDING),
                upsert("/src/lib.rs", LIB),
                upsert("/secret/key.txt", KEY),
            ],
            vec![upload(README), upload(LANDING), upload(LIB), upload(KEY)],
        )
        .await;
    }
}

fn repo_uri(suffix: &str) -> String {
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
async fn native_web_reads_leave_git_backed_repositories_on_git() {
    let native = native().await;
    native.seed_web_files().await;
    native.set_backend("git").await;
    let files = native
        .read_ok(&repo_uri("files?view=private"), Some(&owner()))
        .await;
    assert!(!paths(&files).contains(&"/secret/key.txt".to_string()));
    let (status, _) = native
        .get_json(
            &repo_uri("files/content?path=secret/key.txt"),
            Some(&owner()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let history = native
        .read_ok(&repo_uri("history?view=private&feed=all"), Some(&owner()))
        .await;
    assert!(
        entry_ids(&history)
            .iter()
            .all(|id| ChangeId::from_hex(id).is_err())
    );
}

#[tokio::test]
async fn native_history_hides_changes_and_files_outside_the_view() {
    let native = native().await;
    let first = native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", README), upsert("/secret/key.txt", KEY)],
            vec![upload(README), upload(KEY)],
        )
        .await;
    let rotated = b"rotated private key\n";
    let hidden = native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/key.txt", rotated)],
            vec![upload(rotated)],
        )
        .await;
    let edited = b"# edited public readme\n";
    let last = native
        .push(
            "public",
            &member(),
            &[upsert("/README.md", edited)],
            vec![upload(edited)],
        )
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
}

#[tokio::test]
async fn native_history_pages_with_cursors_bound_to_the_view() {
    let native = native().await;
    let mut pushed = Vec::new();
    for index in 0..53 {
        let contents = format!("revision {index}\n").into_bytes();
        let path = if index % 5 == 0 {
            "/secret/key.txt"
        } else {
            "/notes.txt"
        };
        pushed.push(
            native
                .push(
                    "private",
                    &owner(),
                    &[upsert(path, &contents)],
                    vec![upload(&contents)],
                )
                .await
                .change_id
                .to_hex(),
        );
    }
    let first = native.read_ok(&repo_uri("history"), None).await;
    let first_ids = entry_ids(&first);
    assert_eq!(first_ids.len(), 42);
    assert_eq!(first["next_cursor"], Value::Null);

    let full = native
        .read_ok(&repo_uri("history?view=private"), Some(&owner()))
        .await;
    assert_eq!(entry_ids(&full).len(), 50);
    let cursor = full["next_cursor"].as_str().unwrap().to_string();
    let rest = native
        .read_ok(
            &repo_uri(&format!("history?view=private&before={cursor}")),
            Some(&owner()),
        )
        .await;
    let mut all = entry_ids(&full);
    all.extend(entry_ids(&rest));
    pushed.reverse();
    assert_eq!(all, pushed);
    assert_eq!(rest["next_cursor"], Value::Null);

    let (status, _) = native
        .get_json(&repo_uri(&format!("history?before={cursor}")), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let searched = native
        .read_ok(&repo_uri("history?search=NATIVE%20change"), None)
        .await;
    assert_eq!(entry_ids(&searched).len(), 42);
    let none = native
        .read_ok(&repo_uri("history?search=absent"), None)
        .await;
    assert!(entry_ids(&none).is_empty());
}

#[tokio::test]
async fn native_repositories_refuse_git_requests_with_a_clear_conflict() {
    let native = native().await;
    native.seed_web_files().await;
    let body = serde_json::json!({"name": "native-change", "view": "private"}).to_string();
    let (status, bytes) = native
        .call("POST", &repo_uri("requests"), Some(&owner()), Some(body))
        .await;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("native Scope VCS"), "{text}");
}

#[tokio::test]
async fn native_web_reads_resolve_update_versions_through_the_view() {
    let native = native().await;
    let first = native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", README), upsert("/secret/key.txt", KEY)],
            vec![upload(README), upload(KEY)],
        )
        .await
        .change_id
        .to_hex();
    let edited = b"# edited public readme\n";
    let rotated = b"rotated private key\n";
    let second = native
        .push(
            "private",
            &owner(),
            &[
                upsert("/README.md", edited),
                upsert("/secret/key.txt", rotated),
                upsert("/src/lib.rs", LIB),
            ],
            vec![upload(edited), upload(rotated), upload(LIB)],
        )
        .await
        .change_id
        .to_hex();
    let hidden = native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/key.txt", KEY)],
            vec![upload(KEY)],
        )
        .await
        .change_id
        .to_hex();

    for bearer in [Some(member()), None] {
        let bearer = bearer.as_deref();
        let at_first = native
            .read_ok(&repo_uri(&format!("files?update={first}")), bearer)
            .await;
        assert_eq!(paths(&at_first), ["/README.md"]);
        assert_eq!(at_first[0]["oid"], blob_id(README).to_hex());
        let at_second = native
            .read_ok(&repo_uri(&format!("files?update={second}")), bearer)
            .await;
        assert_eq!(paths(&at_second), ["/README.md", "/src/lib.rs"]);
        let readme = native
            .read_ok(
                &repo_uri(&format!("files/content?update={first}&path=README.md")),
                bearer,
            )
            .await;
        assert_eq!(readme["content"]["text"], "# public readme\n");
        for update in [&first, &second] {
            let (status, body) = native
                .get_json(
                    &repo_uri(&format!(
                        "files/content?update={update}&path=secret/key.txt"
                    )),
                    bearer,
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            assert!(!body.to_string().contains("private key"), "{body}");
        }
        for uri in [
            format!("files?update={hidden}"),
            format!("files/content?update={hidden}&path=README.md"),
        ] {
            let (status, body) = native.get_json(&repo_uri(&uri), bearer).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
        }
    }

    let full = native
        .read_ok(
            &repo_uri(&format!("files?view=private&update={first}")),
            Some(&owner()),
        )
        .await;
    assert_eq!(paths(&full), ["/README.md", "/secret/key.txt"]);
    let key = native
        .read_ok(
            &repo_uri(&format!(
                "files/content?view=private&update={second}&path=secret/key.txt"
            )),
            Some(&owner()),
        )
        .await;
    assert_eq!(key["content"]["text"], "rotated private key\n");
    assert_eq!(key["label"], "private");
    let key = native
        .read_ok(
            &repo_uri(&format!(
                "files/content?view=private&update={hidden}&path=secret/key.txt"
            )),
            Some(&owner()),
        )
        .await;
    assert_eq!(key["content"]["text"], "private key material\n");

    let (status, _) = native
        .get_json(&repo_uri("files?update=not-a-change"), Some(&owner()))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = native
        .get_json(&repo_uri("files?request=req_missing"), Some(&owner()))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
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

#[tokio::test]
async fn native_repository_made_public_is_readable_on_the_first_anonymous_read() {
    let native = native().await;
    native.set_policy("private", &[]).await;
    native.seed_web_files().await;
    for uri in [
        format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
        repo_uri("files"),
        repo_uri("history"),
    ] {
        let (status, body) = native.get_json(&uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
    }

    native.set_rules(&[("/secret/**", "private")]).await;
    let files = native.read_ok(&repo_uri("files"), None).await;
    assert_eq!(paths(&files), ["/README.html", "/README.md", "/src/lib.rs"]);
    native
        .read_ok(
            &format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
            None,
        )
        .await;

    native.set_policy("private", &[]).await;
    for uri in [
        format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
        format!("/v1/users/{TEST_REPO_OWNER}/repos"),
        repo_uri("files"),
        repo_uri("history"),
    ] {
        let (status, body) = native.get_json(&uri, None).await;
        if uri.ends_with("/repos") {
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            assert_eq!(body["repositories"], serde_json::json!([]), "{body}");
        } else {
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
        }
    }
}

#[tokio::test]
async fn native_web_reads_fail_closed_when_native_vcs_is_disabled() {
    let native = native().await;
    native.seed_web_files().await;
    let mut state = native.state.clone();
    state.native_vcs_enabled = false;
    let disabled = Native {
        app: router(state.clone()),
        state,
    };
    for bearer in [Some(owner()), Some(member()), None] {
        for uri in [
            repo_uri("files"),
            repo_uri("files/content?path=README.md"),
            repo_uri("history"),
        ] {
            let (status, body) = disabled.get_json(&uri, bearer.as_deref()).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{uri}: {body}");
        }
    }
}

#[tokio::test]
async fn native_repositories_refuse_request_asks_with_a_clear_conflict() {
    let native = native().await;
    native.seed_web_files().await;
    let body = serde_json::json!({"title": "native ask", "text_markdown": "please"}).to_string();
    let (status, bytes) = native
        .call(
            "POST",
            &repo_uri("requests/asks"),
            Some(&member()),
            Some(body),
        )
        .await;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("native Scope VCS"), "{text}");
}

#[tokio::test]
async fn native_pushes_advance_repository_versions_and_notify_web_subscribers() {
    let native = native().await;
    let summary_uri = routes::repo(TEST_REPO_OWNER, TEST_REPO_NAME);
    let (status, before) = native.get_json(&summary_uri, Some(&owner())).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    let before_change = before["change_version"].as_u64().unwrap();
    let before_content = before["content_version"].as_u64().unwrap();

    let mut events = native.state.repo_events.subscribe(TEST_REPO_ID);
    let content = b"updated content\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", &content)],
            vec![upload(&content)],
        )
        .await;

    let (status, after) = native.get_json(&summary_uri, Some(&owner())).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    let after_change = after["change_version"].as_u64().unwrap();
    let after_content = after["content_version"].as_u64().unwrap();
    assert!(after_change > before_change, "{before} -> {after}");
    assert!(after_content > before_content, "{before} -> {after}");

    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.event.repo_id, TEST_REPO_ID);
    assert_eq!(event.event.version, after_change);
}

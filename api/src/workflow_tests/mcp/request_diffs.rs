use super::super::native_vcs::{MEMBER_SUBJECT, member, native};
use super::*;

#[tokio::test]
async fn request_diff_pages_through_every_file_the_reader_can_see() {
    let native = native().await;
    native.seed_main().await;
    let resource = public_mcp_resource().unwrap();
    for (agent, subject) in [
        (OWNER_AGENT, TEST_CLERK_USER_ID),
        (OUTSIDER_AGENT, MEMBER_SUBJECT),
    ] {
        grant(&native.state, agent, subject, &["read"], &resource);
    }
    let request_id = native.start_request_id(&member(), "many", "public").await;
    let long = "界 \"quoted\" line\n".repeat(1_200).into_bytes();
    let oversized = "one more line of text\n".repeat(4_000).into_bytes();
    let files: [(&str, &[u8]); 7] = [
        ("/README.md", b"edited\n"),
        ("/docs/a.md", &long),
        ("/docs/b.md", &oversized),
        ("/docs/blob.bin", b"\xff\xfe\x00binary"),
        ("/plans/hidden.md", b"hidden later\n"),
        ("/src/c.md", &long),
        ("/zz/hidden.md", b"hidden later\n"),
    ];
    let revised = native
        .revise_files(("public", &member()), &request_id, &files)
        .await;
    native.submit(&member(), &request_id).await;
    native
        .set_rules(&[
            ("/secret/**", "private"),
            ("/plans/**", "private"),
            ("/zz/**", "private"),
        ])
        .await;
    let call = async |agent: &str, extra: Value| {
        let mut arguments = json!({
            "repo": format!("{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
            "request": request_id,
            "revision": revised.revision_id,
        });
        for (name, value) in extra.as_object().unwrap() {
            arguments[name] = value.clone();
        }
        let call = legacy_call("request_diff", arguments);
        let response = rpc(&native.app, Some(agent), call).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };

    let visible = [
        "README.md",
        "docs/a.md",
        "docs/b.md",
        "docs/blob.bin",
        "src/c.md",
    ];
    let everything = files.map(|(path, _)| path.trim_start_matches('/'));
    for (agent, expected) in [(OWNER_AGENT, &everything[..]), (OUTSIDER_AGENT, &visible)] {
        let mut found = Vec::new();
        let mut after = Value::Null;
        loop {
            let answer = call(agent, json!({ "diffs": true, "after": after })).await;
            assert_eq!(answer["isError"], false, "{answer}");
            assert!(agent == OWNER_AGENT || !answer.to_string().contains("hidden"));
            let page = &answer["structuredContent"];
            let shown = page["files"].as_array().unwrap();
            assert!(shown.len() == 1 || page.to_string().len() < 50_000);
            found.extend(shown.iter().cloned());
            after = page["next_after"].clone();
            if after.is_null() {
                break;
            }
        }
        let paths = found.iter().map(|file| file["path"].as_str().unwrap());
        assert_eq!(paths.collect::<Vec<_>>(), expected);
        for file in found {
            let single = call(agent, json!({ "path": file["path"] })).await;
            assert_eq!(single["structuredContent"], file);
        }
    }
    let unclear = call(OWNER_AGENT, json!({ "diffs": true, "path": "README.md" })).await;
    assert_eq!(unclear["isError"], true);
}

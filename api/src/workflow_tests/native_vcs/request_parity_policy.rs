use super::{
    request_parity::{anchor, delete, repo_uri},
    requests::{README, revision},
    *,
};
use serde_json::{Value, json};

const PLANS_PRIVATE: &[(&str, &str)] = &[("/secret/**", "private"), ("/plans/**", "private")];

impl Native {
    async fn stored(&self, zone_name: &str, bytes: &[u8]) -> bool {
        !self
            .state
            .metadata
            .native_vcs()
            .stored_objects(TEST_REPO_ID, &[zone(zone_name)], &[blob_id(bytes)], false)
            .await
            .unwrap()
            .is_empty()
    }

    async fn release_closed_pins(&self, round: &str) {
        for step in ["one", "two"] {
            let bytes = format!("{round} {step}\n");
            self.push_public("/churn.txt", bytes.as_bytes()).await;
        }
        self.prune_public().await;
    }

    async fn labeled_files(&self, query: &str) -> Vec<(String, String)> {
        let uri = repo_uri(&format!("files?{query}"));
        let files = self.json_ok("GET", &uri, &owner(), None).await;
        files
            .as_array()
            .unwrap()
            .iter()
            .map(|file| {
                let field = |name: &str| file[name].as_str().unwrap().to_string();
                (field("path"), field("label"))
            })
            .collect()
    }

    async fn start_public_stacked(
        &self,
        parent_id: &str,
        parent: &scope_vcs::NativeRequestRevisionResponse,
    ) -> String {
        let base = json!({
            "kind": "request", "request_id": parent_id,
            "revision_id": parent.revision_id, "head_oid": parent.head_oid,
        });
        self.start_with(
            &member(),
            json!({"name": "public-child", "view": "public", "base": base}),
        )
        .await
    }
}

fn refused_as_unreadable((status, body): (StatusCode, Value)) {
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("can no longer be read"), "{body}");
}

#[tokio::test]
async fn native_stacked_requests_pin_and_check_objects_inherited_from_their_parent() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let inherited = b"only the parent adds this\n";
    let parent_id = native
        .start_request_id(&owner(), "pin-parent", "private")
        .await;
    let parent = native
        .revise_files(author, &parent_id, &[("/docs/inherited.md", inherited)])
        .await;
    native.submit(&owner(), &parent_id).await;
    let child_id = native.start_stacked(&parent_id, &parent, "pin-child").await;
    native
        .revise_files(author, &child_id, &[("/docs/child.md", README)])
        .await;
    native.submit(&owner(), &child_id).await;

    native.close(&parent_id).await;
    native.release_closed_pins("parent").await;
    assert!(
        native.stored("public", inherited).await,
        "the open child pins the object it inherits from its parent"
    );
    native.close(&child_id).await;
    native.release_closed_pins("child").await;
    assert!(!native.stored("public", inherited).await);
    assert!(native.stored("public", README).await);
    refused_as_unreadable(native.reopen(&child_id).await);
}

#[tokio::test]
async fn native_closed_requests_refuse_reopen_after_their_paths_are_reclassified() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&member(), "reclassified", "public")
        .await;
    let member_bearer = member();
    native
        .revise_files(
            ("public", &member_bearer),
            &request_id,
            &[("/plans/secret.md", README)],
        )
        .await;
    native.submit(&member(), &request_id).await;
    native.close(&request_id).await;
    assert!(native.stored("public", README).await);

    native.set_rules(PLANS_PRIVATE).await;
    refused_as_unreadable(native.reopen(&request_id).await);
    let state = native
        .json_ok(
            "GET",
            &super::requests::request_uri(&request_id, ""),
            &owner(),
            None,
        )
        .await;
    assert_eq!(state["request"]["state"], "Closed", "{state}");
}

#[tokio::test]
async fn native_stacked_request_files_follow_paths_across_reclassified_zones() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let parent_id = native
        .start_request_id(&owner(), "zone-parent", "private")
        .await;
    let parent = native
        .revise_files(
            author,
            &parent_id,
            &[("/plans/moved.md", b"v1\n"), ("/plans/gone.md", b"gone\n")],
        )
        .await;
    native.submit(&owner(), &parent_id).await;
    native.set_rules(PLANS_PRIVATE).await;
    let child_id = native
        .start_stacked(&parent_id, &parent, "zone-child")
        .await;
    let ops = vec![upsert("/plans/moved.md", b"v2\n"), delete("/plans/gone.md")];
    native
        .revise(
            "private",
            &owner(),
            &child_id,
            &revision(ops, vec![upload(b"v2\n")]),
        )
        .await;

    let query = format!("request={child_id}");
    let label = |path: &str, label: &str| (path.to_string(), label.to_string());
    assert_eq!(
        native.labeled_files(&query).await,
        [
            label("/README.md", "public"),
            label("/plans/moved.md", "private"),
            label("/secret/key.txt", "private"),
        ]
    );
    let (status, moved) = native
        .content(&owner(), &format!("{query}&path=plans/moved.md"))
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["content"]["text"], "v2\n");
    assert_eq!(moved["label"], "private");
    let (status, gone) = native
        .content(&owner(), &format!("{query}&path=plans/gone.md"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{gone}");
    assert_eq!(
        native.labeled_files(&format!("{query}&view=public")).await,
        [label("/README.md", "public")]
    );
}

#[tokio::test]
async fn native_restricted_readers_cannot_probe_commits_that_touch_hidden_paths() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native.start_request_id(&member(), "mixed", "public").await;
    let member_bearer = member();
    let revised = native
        .revise_files(
            ("public", &member_bearer),
            &request_id,
            &[("/plans/secret.md", b"plan\n"), ("/README.md", b"readme\n")],
        )
        .await;
    native.submit(&member(), &request_id).await;
    let at_commit = |commit_oid: &str, path: &str| {
        json!({
            "revision_id": revised.revision_id, "commit_oid": commit_oid,
            "path": path, "lines": null,
        })
    };
    let head = revised.head_oid.as_str();
    assert_eq!(
        native
            .discuss(
                &member(),
                &request_id,
                "before",
                at_commit(head, "README.md")
            )
            .await,
        StatusCode::OK
    );

    native.set_rules(PLANS_PRIVATE).await;
    let guess = "b".repeat(40);
    for (id, commit_oid, path) in [
        ("visible-path", head, "README.md"),
        ("hidden-path", head, "plans/secret.md"),
        ("guessed-visible", guess.as_str(), "README.md"),
        ("guessed-hidden", guess.as_str(), "plans/secret.md"),
    ] {
        let probe = at_commit(commit_oid, path);
        assert_eq!(
            native.discuss(&member(), &request_id, id, probe).await,
            StatusCode::NOT_FOUND,
            "{id}"
        );
    }
    let readme = anchor(&revised.revision_id, "README.md", None);
    assert_eq!(
        native.discuss(&member(), &request_id, "file", readme).await,
        StatusCode::OK
    );
    let hidden = anchor(&revised.revision_id, "plans/secret.md", None);
    assert_eq!(
        native
            .discuss(&member(), &request_id, "hidden", hidden)
            .await,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn native_public_stacked_requests_reopen_onto_their_landed_parent() {
    let native = native().await;
    let member_bearer = member();
    let author = ("public", member_bearer.as_str());
    let parent_id = native
        .start_request_id(&member(), "empty-parent", "public")
        .await;
    let parent = native
        .revise_files(author, &parent_id, &[("/docs/parent.md", b"parent\n")])
        .await;
    native.submit(&member(), &parent_id).await;
    let child_id = native.start_public_stacked(&parent_id, &parent).await;
    native
        .revise_files(author, &child_id, &[("/docs/child.md", b"child\n")])
        .await;
    native.submit(&member(), &child_id).await;
    native.close(&child_id).await;
    let (status, merged) = native.merge_request(&parent_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");

    let (status, reopened) = native.reopen(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["request"]["change"]["base"]["kind"], "main");
    let (status, merged) = native.merge_request(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(
        native.main_file("/docs/child.md").await.unwrap(),
        b"child\n"
    );
}

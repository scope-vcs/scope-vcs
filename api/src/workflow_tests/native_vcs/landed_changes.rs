use super::{requests::request_uri, *};
use serde_json::{Value, json};

const REVIEWER_SUBJECT: &str = "user_native_reviewer";
const REVIEWER_EMAIL: &str = "native-reviewer@example.com";

impl Native {
    async fn change_repository_as_each_request_change_lands(&self, removed_on_merge: &str) {
        self.sql(&format!(
            "CREATE FUNCTION land_another_change() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 UPDATE scope_repositories SET change_version = change_version + 1
                     WHERE id = '{TEST_REPO_ID}';
                 IF NEW.kind = 'Merged' THEN
                     DELETE FROM scope_repository_members WHERE user_id = '{removed_on_merge}';
                 END IF;
                 RETURN NULL;
             END $$;
             CREATE CONSTRAINT TRIGGER land_another_change AFTER INSERT ON scope_request_events
                 DEFERRABLE INITIALLY DEFERRED
                 FOR EACH ROW EXECUTE FUNCTION land_another_change()"
        ))
        .await;
    }
}

fn answered_mains(answer: &Value) -> (&Value, &Value) {
    let request = &answer["request"];
    (
        &request["merged_main_oid"],
        &request["mergeability"]["current_main_oid"],
    )
}

#[tokio::test]
async fn landed_request_changes_are_answered_when_another_change_lands_right_behind() {
    let native = native().await;
    native.set_policy("private", &[]).await;
    let reviewer = add_test_member(
        &native.state,
        (REVIEWER_SUBJECT, "native-reviewer", REVIEWER_EMAIL),
        RepositoryMemberPermissions {
            can_push: true,
            can_change_file_visibility: false,
            view: view("private"),
        },
    )
    .await;
    let reviewer_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", REVIEWER_SUBJECT);
    native.seed_main().await;
    let request_id = native.start_request_id(&owner(), "landed", "private").await;
    let author = owner();
    native
        .revise_files(
            ("private", &author),
            &request_id,
            &[("/README.md", b"landed\n")],
        )
        .await;
    native
        .change_repository_as_each_request_change_lands(&reviewer_id)
        .await;

    let asks = format!("/v1/repos/{TEST_REPO_ID}/requests/asks");
    let ask = |suffix: &str| request_uri("r-1", suffix);
    let mut refused = Vec::new();
    for (step, method, uri, body) in [
        (
            "edit",
            "PATCH",
            request_uri(&request_id, ""),
            Some(json!({"title": "Landed"})),
        ),
        (
            "submit",
            "POST",
            request_uri(&request_id, "/submit"),
            Some(json!({})),
        ),
        ("close", "DELETE", request_uri(&request_id, ""), None),
        ("reopen", "POST", request_uri(&request_id, "/reopen"), None),
        (
            "ask",
            "POST",
            asks,
            Some(json!({"title": "Ask", "text_markdown": "", "view": "private"})),
        ),
        ("start work", "POST", ask("/work"), None),
        ("release work", "DELETE", ask("/work"), None),
        (
            "attach change",
            "POST",
            ask("/change"),
            Some(json!({"name": "attached"})),
        ),
    ] {
        let (status, body) = native.json(method, &uri, &owner(), body).await;
        if status != StatusCode::OK {
            refused.push((step, status, body));
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");

    let uri = request_uri(&request_id, "/merge");
    let merged = native.json_ok("POST", &uri, &reviewer, None).await;
    let landed = native
        .json_ok("GET", &request_uri(&request_id, ""), &owner(), None)
        .await;
    assert_eq!(landed["request"]["state"], "Merged", "{landed}");
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    assert_eq!(answered_mains(&merged), answered_mains(&landed));
    let (status, _) = native
        .json("GET", &request_uri(&request_id, ""), &reviewer, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_merge_tells_its_author_only_the_main_their_view_reads() {
    let native = native().await;
    native.seed_main().await;
    let author = member();
    let request_id = native.start_request_id(&author, "narrow", "public").await;
    let files: [(&str, &[u8]); 1] = [("/README.md", b"narrow\n")];
    native
        .revise_files(("public", &author), &request_id, &files)
        .await;
    native.submit(&author, &request_id).await;

    let merged = native
        .json_ok("POST", &request_uri(&request_id, "/merge"), &author, None)
        .await;
    let read_by_author = native
        .json_ok("GET", &request_uri(&request_id, ""), &author, None)
        .await;
    let read_by_owner = native
        .json_ok("GET", &request_uri(&request_id, ""), &owner(), None)
        .await;
    assert_eq!(answered_mains(&merged), answered_mains(&read_by_author));
    let (landed, current) = answered_mains(&merged);
    assert!(landed.is_null(), "{merged}");
    assert!(current.is_string(), "{merged}");
    assert_ne!(current, answered_mains(&read_by_owner).1);
}

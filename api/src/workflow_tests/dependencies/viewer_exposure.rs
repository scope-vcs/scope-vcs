use super::non_interference::{projection_config, view};
use super::*;
use crate::dependency_analysis::analyze_claim_for_tests;

const FILES: &[(&str, &str)] = &[
    (
        "public/app.ts",
        "import { help } from './helper';\nexport const app = help;\n",
    ),
    ("public/helper.ts", "export const help = 1;\n"),
    (
        "partners/sdk.ts",
        "import { help } from '../public/helper';\nexport const sdk = help;\n",
    ),
    (
        "private/secret.ts",
        "import { help } from '../public/helper';\nexport const secret = help;\n",
    ),
];

const PARTNER_SUBJECT: &str = "viewer_exposure_partner";
const PARTNER_EMAIL: &str = "viewer-exposure-partner@example.com";

async fn analyzed_repository(config: scope_domain::repo_config::RepoConfig) -> AppState {
    let state = native_state(config).await;
    seed(&state, "add viewer exposure fixture", FILES).await;
    analyze_next_claim(&state).await;
    state
}

async fn analyze_next_claim(state: &AppState) {
    let claim = state
        .metadata
        .jobs()
        .claim_dependency_analysis(
            "dependency-viewer-exposure-test",
            DEPENDENCY_ANALYZER_VERSION,
            unix_now(),
            60,
            &[],
        )
        .await
        .unwrap()
        .unwrap();
    analyze_claim_for_tests(state, claim).await.unwrap();
}

async fn add_partner(state: &AppState) -> String {
    let member_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", PARTNER_SUBJECT);
    let partner = test_user(&member_id, "viewer-exposure-partner", PARTNER_EMAIL);
    insert_test_user(state, partner).await;
    mutate_test_repo(state, |repo| {
        repo.collaboration.members.push(test_repository_member(
            TEST_REPO_ID,
            &member_id,
            RepositoryMemberPermissions::read_only(view("partners")),
        ));
    })
    .await;
    bearer_header_for(PARTNER_SUBJECT, PARTNER_EMAIL)
}

async fn read_view_file(
    state: &AppState,
    view_id: &str,
    path: &str,
    authorization: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let file = scope_api_contract::routes::repo_view_dependency_file("owner", "repo", view_id);
    state
        .get(format!("{file}?path={path}"), authorization)
        .bytes()
        .await
}

async fn visible_map(
    state: &AppState,
    view_id: &str,
    path: &str,
    authorization: Option<&str>,
) -> serde_json::Value {
    let (status, body) = read_view_file(state, view_id, path, authorization).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{view_id} {path}: {}",
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).unwrap()
}

fn dependent_paths(map: &serde_json::Value) -> Vec<&str> {
    map["file"]["direct_dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|neighbor| neighbor["key"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readers_see_only_their_views_dependency_map_and_hidden_paths_look_absent() {
    let state = analyzed_repository(projection_config()).await;
    let partner = add_partner(&state).await;

    let anonymous = visible_map(&state, "public", "public/helper.ts", None).await;
    assert_eq!(anonymous["view"], "public");
    assert_eq!(anonymous["status"], "Ready");
    assert_eq!(anonymous["file"]["path"], "public/helper.ts");
    assert_eq!(dependent_paths(&anonymous), ["public/app.ts"]);
    let rendered = anonymous.to_string();
    for hidden in ["partners/", "private/", "secret", "sdk"] {
        assert!(!rendered.contains(hidden), "{hidden}: {rendered}");
    }

    let absent = read_view_file(&state, "public", "does/not/exist.ts", None).await;
    assert_eq!(absent.0, StatusCode::NOT_FOUND);
    for (view_id, path, authorization) in [
        ("public", "private/secret.ts", None),
        ("public", "partners/sdk.ts", None),
        ("partners", "public/helper.ts", None),
        ("private", "private/secret.ts", None),
        ("not-a-view", "public/helper.ts", None),
        ("NOT A VIEW", "public/helper.ts", None),
        ("private", "private/secret.ts", Some(partner.as_str())),
        ("public", "private/secret.ts", Some(partner.as_str())),
        ("partners", "private/secret.ts", Some(partner.as_str())),
    ] {
        assert_eq!(
            read_view_file(&state, view_id, path, authorization).await,
            absent,
            "{view_id} {path}"
        );
    }

    let partner_map = visible_map(&state, "partners", "public/helper.ts", Some(&partner)).await;
    assert_eq!(partner_map["view"], "partners");
    assert_eq!(
        dependent_paths(&partner_map),
        ["partners/sdk.ts", "public/app.ts"]
    );
    let rendered = partner_map.to_string();
    assert!(!rendered.contains("private/"), "{rendered}");
    assert!(!rendered.contains("secret"), "{rendered}");

    let owner = bearer_header();
    let full = visible_map(&state, "private", "public/helper.ts", Some(&owner)).await;
    assert_eq!(
        dependent_paths(&full),
        ["partners/sdk.ts", "private/secret.ts", "public/app.ts"]
    );
}

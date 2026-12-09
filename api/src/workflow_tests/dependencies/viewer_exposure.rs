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
        )
        .await
        .unwrap()
        .unwrap();
    analyze_claim_for_tests(state, claim).await.unwrap();
}

async fn add_partner(state: &AppState) -> String {
    let member_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", PARTNER_SUBJECT);
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            &member_id,
            "viewer-exposure-partner",
            PARTNER_EMAIL,
        ))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                &member_id,
                RepositoryMemberPermissions::read_only(view("partners")),
            ));
        })
        .await
        .unwrap();
    bearer_header_for(PARTNER_SUBJECT, PARTNER_EMAIL)
}

async fn read_view_file(
    state: &AppState,
    view_id: &str,
    path: &str,
    authorization: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let response = api_request(
        router(state.clone()),
        "GET",
        &format!(
            "{}?path={path}",
            scope_api_contract::routes::repo_view_dependency_file("owner", "repo", view_id)
        ),
        authorization,
        None,
    )
    .await;
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, body)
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_private_only_repository_answers_every_outsider_with_the_same_not_found() {
    let mut config = projection_config();
    config.files.rules.clear();
    let state = analyzed_repository(config).await;
    let outsider = bearer_header_for(
        "viewer_exposure_outsider",
        "viewer-exposure-outsider@example.com",
    );

    let absent = read_view_file(&state, "public", "does/not/exist.ts", None).await;
    assert_eq!(absent.0, StatusCode::NOT_FOUND);
    for view_id in ["public", "partners", "private"] {
        for path in ["public/helper.ts", "private/secret.ts"] {
            for authorization in [None, Some(outsider.as_str())] {
                assert_eq!(
                    read_view_file(&state, view_id, path, authorization).await,
                    absent,
                    "{view_id} {path} {}",
                    authorization.is_some()
                );
            }
        }
    }
    let owner = bearer_header();
    let full = visible_map(&state, "private", "public/helper.ts", Some(&owner)).await;
    assert_eq!(full["status"], "Ready");
}

async fn public_manifest_hash(state: &AppState) -> String {
    state
        .metadata
        .repositories()
        .projected_view_dependency_graph_state(
            "owner",
            "repo",
            Some(test_owner_id().as_str()),
            Some(&view("public")),
            None,
        )
        .await
        .unwrap()
        .unwrap()
        .graph_key
        .unwrap()
        .view_manifest_hash
}

fn dependency_paths(map: &serde_json::Value) -> Vec<&str> {
    map["file"]["direct_dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|neighbor| neighbor["key"].as_str().unwrap())
        .collect()
}

async fn commit_private_change(state: &AppState) {
    let edited = "import { help } from '../public/helper';\nexport const secret = help + 1;\n";
    seed(
        state,
        "edit the private secret",
        &[("private/secret.ts", edited)],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readers_never_see_a_projection_the_current_visibility_config_no_longer_matches() {
    let state = analyzed_repository(projection_config()).await;
    let ready = visible_map(&state, "public", "public/app.ts", None).await;
    assert_eq!(ready["status"], "Ready");
    assert_eq!(dependency_paths(&ready), ["public/helper.ts"]);
    let manifest = public_manifest_hash(&state).await;

    commit_private_change(&state).await;
    assert_eq!(
        visible_map(&state, "public", "public/app.ts", None).await,
        ready
    );
    analyze_next_claim(&state).await;
    assert_eq!(public_manifest_hash(&state).await, manifest);
    assert_eq!(
        visible_map(&state, "public", "public/app.ts", None).await,
        ready
    );

    set_test_file_zones(
        &state,
        &[
            ("/public/**", "public"),
            ("/partners/**", "partner-sdk"),
            ("/public/helper.ts", "private"),
        ],
    )
    .await;

    let absent = read_view_file(&state, "public", "does/not/exist.ts", None).await;
    assert_eq!(absent.0, StatusCode::NOT_FOUND);
    assert_eq!(
        read_view_file(&state, "public", "public/helper.ts", None).await,
        absent
    );
    let stale = visible_map(&state, "public", "public/app.ts", None).await;
    assert_eq!(
        stale,
        serde_json::json!({
            "view": "public",
            "status": "Pending",
            "file": null,
            "error": null,
        })
    );

    analyze_next_claim(&state).await;
    let reprojected = visible_map(&state, "public", "public/app.ts", None).await;
    assert_eq!(reprojected["status"], "Ready");
    assert_eq!(dependency_paths(&reprojected), Vec::<&str>::new());
    assert!(
        !reprojected.to_string().contains("public/helper.ts"),
        "{reprojected}"
    );
    assert_eq!(
        read_view_file(&state, "public", "public/helper.ts", None).await,
        absent
    );
}

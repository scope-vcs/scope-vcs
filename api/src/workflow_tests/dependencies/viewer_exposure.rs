use super::non_interference::projection_config;
use super::*;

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

async fn analyzed_repository(config: scope_domain::repo_config::RepoConfig) -> AppState {
    let state = configured_state(config).await;
    seed(&state, "add viewer exposure fixture", FILES).await;
    analyze_main(&state).await;
    state
}

async fn add_partner(state: &AppState) -> String {
    let identity = (
        "viewer_exposure_partner",
        "viewer-exposure-partner",
        "viewer-exposure-partner@example.com",
    );
    let permissions = RepositoryMemberPermissions::read_only(view("partners"));
    add_test_member(state, identity, permissions).await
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

const REACHABILITY: &str = "/v1/repos/owner/repo/dependencies/reachability";

fn reachability_of(path: &str, profile: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("path", path)
        .append_pair("profile", profile)
        .finish();
    format!("{REACHABILITY}?{query}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reachability_of_one_file_matches_its_entry_in_the_full_list() {
    const ODD: &str = "src/ü #1 & 50%25 [id]+?x=2.ts";
    const ABSENT: &str = "src/absent.ts";
    let state = configured_state(projection_config()).await;
    let files = [
        (
            "package.json",
            r#"{ "name": "fixture", "main": "src/main.ts" }"#,
        ),
        ("src/main.ts", "import { used } from './used';\nused();\n"),
        ("src/used.ts", "export const used = () => 1;\n"),
        (
            "src/used.test.ts",
            "import { fixture } from './fixture';\nfixture;\n",
        ),
        ("src/fixture.ts", "export const fixture = 1;\n"),
        ("src/orphan.ts", "export const orphan = 1;\n"),
        (ODD, "export const odd = 1;\n"),
    ];
    seed(&state, "add reachability fixture", &files).await;
    analyze_main(&state).await;
    let owner = bearer_header();

    let mut statuses = std::collections::BTreeSet::new();
    for profile in ["All", "Production"] {
        let list = state.get(format!("{REACHABILITY}?profile={profile}"), &owner);
        let list = list.ok().await;
        let entries = list["reachability"]["entries"].as_array().unwrap();
        assert!(
            entries.iter().any(|entry| entry["path"] == ODD),
            "{entries:?}"
        );
        for path in files.map(|(path, _)| path).into_iter().chain([ABSENT]) {
            let expected = entries.iter().filter(|entry| entry["path"] == path);
            let expected = expected.collect::<Vec<_>>();
            let one = state.get(reachability_of(path, profile), &owner).ok().await;
            assert_eq!(one["status"], list["status"]);
            assert_eq!(
                one["reachability"]["commit_oid"],
                list["reachability"]["commit_oid"]
            );
            assert_eq!(
                one["reachability"]["entries"],
                serde_json::json!(expected),
                "{path} {profile}"
            );
            statuses.extend(expected.iter().map(|entry| entry["status"].to_string()));
        }
    }
    assert!(statuses.len() > 1, "{statuses:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn naming_a_file_tells_readers_without_the_full_view_nothing_new_about_it() {
    let state = analyzed_repository(projection_config()).await;
    let partner = add_partner(&state).await;
    let outsider = bearer_header_for("reachability_outsider", "outsider@example.com");

    for reader in [None, Some(partner.as_str()), Some(outsider.as_str())] {
        let refused = state.get(REACHABILITY, reader).bytes().await;
        assert!(refused.0.is_client_error(), "{reader:?}: {}", refused.0);
        for path in [
            "private/secret.ts",
            "private/absent.ts",
            "public/helper.ts",
            "../private/secret.ts",
        ] {
            assert_eq!(
                state
                    .get(reachability_of(path, "All"), reader)
                    .bytes()
                    .await,
                refused,
                "{reader:?} {path}"
            );
        }
    }
}

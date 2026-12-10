use super::*;
use requests::{closed_fixture, create_owner_request, create_public_request, open_fixture};

const REQUEST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OPEN_PUBLIC_REQUESTS: u64 = 8;
const SECTIONS: [&str; 4] = ["active", "unclaimed", "set_aside", "done"];

struct WireBudget {
    path: &'static str,
    ceiling_bytes: usize,
}

const REPO_SUMMARY: WireBudget = WireBudget {
    path: "repo summary",
    ceiling_bytes: 800,
};
const QUEUE_BOOTSTRAP: WireBudget = WireBudget {
    path: "queue bootstrap",
    ceiling_bytes: 16_000,
};
const QUEUE_LEGACY_SECTIONS: WireBudget = WireBudget {
    path: "queue four legacy section reads",
    ceiling_bytes: 16_000,
};
const REQUEST_STATE: WireBudget = WireBudget {
    path: "request state",
    ceiling_bytes: 3_400,
};
const REQUEST_TIMELINE: WireBudget = WireBudget {
    path: "request timeline",
    ceiling_bytes: 200,
};

async fn body_bytes(app: &axum::Router, uri: &str, bearer: Option<&str>) -> Vec<u8> {
    let response = get(app.clone(), uri, bearer).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec()
}

fn within(budget: &WireBudget, bytes: usize) -> Option<String> {
    (bytes > budget.ceiling_bytes).then(|| {
        format!(
            "{} is {bytes} bytes, over its {} byte budget",
            budget.path, budget.ceiling_bytes
        )
    })
}

#[tokio::test]
async fn key_read_paths_stay_within_wire_byte_budgets() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let author_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "budget_author");
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            &author_id,
            "budget-author",
            "budget-author@example.com",
        ))
        .await
        .unwrap();
    for index in 0..OPEN_PUBLIC_REQUESTS {
        let id = format!("req_budget_{index:02}");
        create_public_request(&state, &id, author_id.clone(), REQUEST_HEAD).await;
        open_fixture(&state, &id, 100 + index, &format!("Budget {index}"), "body").await;
    }
    create_owner_request(&state, "req_budget_private", REQUEST_HEAD).await;
    open_fixture(&state, "req_budget_private", 50, "Private", "body").await;
    create_public_request(&state, "req_budget_closed", author_id, REQUEST_HEAD).await;
    closed_fixture(&state, "req_budget_closed", 10, 20, "Closed", "body").await;

    let app = router(state);
    let maintainer = bearer_header();
    let maintainer = Some(maintainer.as_str());
    let summary = body_bytes(&app, "/v1/repos/owner/repo", maintainer).await;
    let bootstrap = body_bytes(
        &app,
        "/v1/repos/owner/repo/requests/queue/bootstrap",
        maintainer,
    )
    .await;
    let mut legacy_sections = 0;
    for section in SECTIONS {
        legacy_sections += body_bytes(
            &app,
            &format!("/v1/repos/owner/repo/requests/queue?section={section}"),
            maintainer,
        )
        .await
        .len();
    }
    let request_state = body_bytes(
        &app,
        "/v1/repos/owner/repo/requests/req_budget_00/state",
        maintainer,
    )
    .await;
    let timeline = body_bytes(
        &app,
        "/v1/repos/owner/repo/requests/req_budget_00/timeline",
        maintainer,
    )
    .await;

    let measured = [
        (&REPO_SUMMARY, summary.len()),
        (&QUEUE_BOOTSTRAP, bootstrap.len()),
        (&QUEUE_LEGACY_SECTIONS, legacy_sections),
        (&REQUEST_STATE, request_state.len()),
        (&REQUEST_TIMELINE, timeline.len()),
    ];
    let over = measured
        .iter()
        .filter_map(|(budget, bytes)| within(budget, *bytes))
        .collect::<Vec<_>>();
    assert!(over.is_empty(), "{}", over.join("\n"));
}

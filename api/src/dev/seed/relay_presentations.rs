use super::{CONTRIBUTOR_ID, collaborators, repo};
use crate::{
    auth::Viewer,
    error::ApiError,
    http::request_presentations::{get_request_presentation, put_request_presentation},
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
};
use scope_api_contract::{PublishRequestPresentation, RequestPresentation};
use scope_domain::{account::UserAccount, requests::RequestState};

const ORDER_RETRIES: &str = r#"<section>
  <scope-visual name="receipts"/>
  <footer>
    <scope-status/>
    <scope-feedback/>
    <scope-merge/>
  </footer>
</section>"#;

const TIMING: &str = r#"<section>
  <small>Retry timing</small>
  <h1>How long until the next attempt?</h1>
  <p>The base delay grows by 250 ms per attempt. Select a bar and vary the jitter to see why the wait can exceed two seconds.</p>
  <scope-visual name="timing"/>
  <footer>
    <scope-status/>
    <scope-feedback/>
    <scope-merge/>
  </footer>
</section>"#;

const HEADERS: &str = r#"<article>
  <header>
    <scope-author/>
    <scope-feedback/>
  </header>
  <h1>Which order is a duplicate?</h1>
  <p>Two customers paid for different orders. The first receipt went missing, so Relay sends order 42 again. Try each header as the unique key at the receiver.</p>
  <scope-visual name="headers"/>
  <h2>One handler, two orders</h2>
  <p>Route both payments to the same handler with <strong>webhook-event</strong>. Store the <strong>idempotency-key</strong> with each order so a replay can be acknowledged safely.</p>
  <footer>
    <scope-changes/>
    <scope-merge/>
  </footer>
</article>"#;

const DELIVERY: &str = r#"<main>
  <header>
    <scope-title/>
    <scope-merge/>
  </header>
  <p>Choose the responses for a single webhook. Try returning a 400 after a 503, then see what happens if every attempt gets a 503.</p>
  <scope-visual name="delivery"/>
  <scope-feedback/>
</main>"#;

pub(super) async fn seed(state: &AppState, owner: &UserAccount) -> Result<(), ApiError> {
    let Some(relay) = state
        .metadata
        .repositories()
        .repository(&owner.handle, "relay")
        .await?
    else {
        return Ok(());
    };
    if relay.incarnation() != repo(owner, "relay")?.incarnation()
        || relay.record.owner_user_id != owner.id
    {
        return Ok(());
    }
    let users = state
        .metadata
        .auth()
        .users_by_ids([CONTRIBUTOR_ID.to_string()])
        .await?;
    let contributor = users
        .get(CONTRIBUTOR_ID)
        .filter(|user| collaborators().contains(user));
    for (id, author, revision, name, layout, source) in [
        (
            "req_relay_order_retries",
            contributor,
            "uploaded",
            "receipts",
            ORDER_RETRIES,
            include_str!("relay-presentations/receipts.html"),
        ),
        (
            "req_demo_ready",
            Some(owner),
            "revision_4",
            "timing",
            TIMING,
            include_str!("relay-presentations/timing.html"),
        ),
        (
            "req_relay_trace",
            Some(owner),
            "uploaded",
            "trace",
            r#"<section>
  <small>Delivery trace</small>
  <h1>What happened before the ping arrived?</h1>
  <p>A final 204 can hide a struggling receiver. Switch between outcomes to see the sequence returned by traceDelivery.</p>
  <scope-visual name="trace"/>
  <footer><scope-status/><scope-changes/><scope-feedback/></footer>
</section>"#,
            include_str!("relay-presentations/trace.html"),
        ),
        (
            "req_relay_headers",
            contributor,
            "uploaded",
            "headers",
            HEADERS,
            include_str!("relay-presentations/headers.html"),
        ),
        (
            "req_relay_delivery",
            contributor,
            "uploaded",
            "delivery",
            DELIVERY,
            include_str!("relay-presentations/delivery.html"),
        ),
    ] {
        let Some(author) = author else { continue };
        let Some(request) = state.metadata.requests().request_by_id(id).await? else {
            continue;
        };
        if request.repo_id != relay.record.id
            || request.author_user_id.as_ref() != Some(&author.id)
            || request.state() != RequestState::Open
        {
            continue;
        }
        let path = || Path((owner.handle.clone(), "relay".into(), id.into()));
        let viewer = Viewer::signed_in(author.clone());
        let Json(current) =
            get_request_presentation(State(state.clone()), viewer.clone(), path()).await?;
        if current.version != 0 || current.revision_id != Some(format!("event_{id}_{revision}")) {
            continue;
        }
        let input = PublishRequestPresentation {
            expected_version: 0,
            expected_revision_id: current.revision_id,
            presentation: Some(RequestPresentation {
                html: layout.into(),
                visuals: [(name.into(), source.into())].into(),
            }),
        };
        let Json(_) =
            put_request_presentation(State(state.clone()), viewer, path(), Json(input)).await?;
    }
    Ok(())
}

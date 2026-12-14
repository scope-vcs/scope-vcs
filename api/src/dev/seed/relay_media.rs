use super::{CONTRIBUTOR_ID, collaborators, repo};
use crate::{
    error::ApiError,
    http::{
        extract::{ScopeUser, WithBody},
        request_attachments, request_media,
    },
    persistence::unix_now,
    state::AppState,
};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{Request, header::AUTHORIZATION},
};
use scope_api_contract::attachments::{
    FinishRequestAttachmentRequest, PrepareRequestAttachmentRequest, RequestAttachmentState,
    RequestAttachmentTargetInput, RequestAttachmentTargetKind,
};
use scope_domain::{
    account::UserAccount,
    requests::{
        CreateRequestDiscussionInput, EditRequestIdentityInput, RequestState,
        create_request_discussion, edit_request_identity,
    },
};
use sha2::{Digest, Sha256};

const DELIVERY: &str = "req_relay_delivery";
const EVENT: &str = "event_relay_delivery_evidence";
const DISCUSSION: &str = "discussion_relay_stop_on_400";
pub(super) const DELIVERY_NOTES: &str = "Retry only 5xx responses. The same event ID travels with every attempt.\n\n## Test notes\n\nInject a transport returning 503 then 204. Check that both requests carry the same key. A 400 should stop immediately.";

pub(super) async fn seed(state: &AppState, owner: &UserAccount) -> Result<(), ApiError> {
    use RequestAttachmentTargetKind::{Description, Discussion};

    let requests = state.metadata.requests();
    let Some(request) = requests.request_by_id(DELIVERY).await? else {
        return Ok(());
    };
    if request.description_markdown != DELIVERY_NOTES
        || request.author_user_id.as_deref() != Some(CONTRIBUTOR_ID)
        || request.state() != RequestState::Open
    {
        return Ok(());
    }
    let expected = repo(owner, "relay")?.incarnation();
    let Some(relay) = state
        .metadata
        .repositories()
        .repository(&owner.handle, "relay")
        .await?
    else {
        return Ok(());
    };
    if relay.incarnation() != expected
        || relay.record.owner_user_id != owner.id
        || request.repo_id != relay.record.id
    {
        return Ok(());
    }
    let events = requests.request_events_by_request_id(DELIVERY).await?;
    if events.iter().any(|event| event.id == EVENT)
        || !events
            .iter()
            .any(|event| event.id == "event_req_relay_delivery_started")
    {
        return Ok(());
    }
    let users = state
        .metadata
        .auth()
        .users_by_ids([CONTRIBUTOR_ID.to_string()])
        .await?;
    let Some(author) = users
        .get(CONTRIBUTOR_ID)
        .filter(|user| collaborators().contains(user))
    else {
        return Ok(());
    };

    let image = upload(
        state,
        owner,
        author,
        Description,
        "retry-delivery.png",
        "image/png",
        include_bytes!("relay-media/retry-delivery.png"),
    )
    .await?;
    let video = upload(
        state,
        owner,
        author,
        Description,
        "three-retries.mp4",
        "video/mp4",
        include_bytes!("relay-media/three-retries.mp4"),
    )
    .await?;
    let stopped = upload(
        state,
        owner,
        author,
        Discussion,
        "stop-on-400.png",
        "image/png",
        include_bytes!("relay-media/stop-on-400.png"),
    )
    .await?;

    let tx = requests.begin_request(DELIVERY, CONTRIBUTOR_ID).await?;
    if tx.repository().incarnation() != expected || tx.event_id_exists(EVENT).await? {
        return Ok(());
    }
    let now = unix_now()?;
    let description = format!(
        "{DELIVERY_NOTES}\n\n![Both attempts sent the same key](/request-attachments/{image})\n\n[Delivery succeeds on the third retry](/request-attachments/{video})"
    );
    let edit = edit_request_identity(
        tx.request().clone(),
        tx.actor(),
        false,
        EditRequestIdentityInput {
            request_id: DELIVERY.into(),
            actor_user_id: CONTRIBUTOR_ID.into(),
            event_id: EVENT.into(),
            title: None,
            description_markdown: Some(description),
            expected_description_markdown: Some(DELIVERY_NOTES.into()),
            now_unix: now,
        },
    )?;
    tx.save_identity_edit(&edit, Some(&edit.request.description_markdown), now)
        .await?;
    let discussion = create_request_discussion(
        edit.request,
        tx.actor(),
        tx.discussion_id_exists(DISCUSSION).await?,
        CreateRequestDiscussionInput {
            request_id: DELIVERY.into(),
            id: DISCUSSION.into(),
            actor_user_id: CONTRIBUTOR_ID.into(),
            client_discussion_id: "seed_relay_stop_on_400".into(),
            body_markdown: format!(
                "I queued a 503, a 400 and a 204. Delivery stopped at the 400 and left the 204 unused.\n\n![Two attempts, then a client error](/request-attachments/{stopped})"
            ),
            anchor: None,
            now_unix: now,
        },
    )?;
    tx.save_created_discussion(&discussion, now).await?;
    tx.commit().await?;
    Ok(())
}

async fn upload(
    state: &AppState,
    owner: &UserAccount,
    author: &UserAccount,
    kind: RequestAttachmentTargetKind,
    filename: &str,
    media_type: &str,
    bytes: &'static [u8],
) -> Result<String, ApiError> {
    let mut input = PrepareRequestAttachmentRequest {
        operation_id: format!("seed_relay_{filename}"),
        target: RequestAttachmentTargetInput {
            kind,
            discussion_id: None,
        },
        filename: filename.into(),
        declared_media_type: media_type.into(),
        size_bytes: bytes.len() as u64,
        sha256: hex::encode(Sha256::digest(bytes)),
    };
    let prepare = |input| {
        request_attachments::prepare(
            State(state.clone()),
            Path((owner.handle.clone(), "relay".into(), DELIVERY.into())),
            WithBody(ScopeUser(author.clone()), Json(input)),
        )
    };
    let Json(prepared) = match prepare(input.clone()).await {
        Err(error) if error.code == scope_api_contract::ErrorCode::AttachmentUploadExpired => {
            input.operation_id = state
                .metadata
                .admin()
                .next_seed_upload_operation(DELIVERY, &author.id, &input.operation_id, unix_now()?)
                .await?;
            prepare(input).await?
        }
        result => result?,
    };
    if prepared.attachment.state != RequestAttachmentState::Prepared {
        return Ok(prepared.attachment.id);
    }
    let transfer = prepared.transfer;
    let request = Request::put(format!("/v1/uploads/{}/parts/1", transfer.upload_id))
        .header(AUTHORIZATION, format!("Bearer {}", transfer.grant))
        .body(Body::from(bytes))
        .map_err(ApiError::internal)?;
    let Json(receipt) = request_media::put_upload_part(
        State(state.clone()),
        Path((transfer.upload_id.clone(), 1)),
        request,
    )
    .await
    .map_err(|error| ApiError::internal_message(format!("uploading {filename}: {error:?}")))?;
    let input = FinishRequestAttachmentRequest {
        upload_id: transfer.upload_id,
        parts: vec![receipt],
    };
    let Json(finished) = request_attachments::finish(
        State(state.clone()),
        Path((
            owner.handle.clone(),
            "relay".into(),
            DELIVERY.into(),
            prepared.attachment.id,
        )),
        WithBody(ScopeUser(author.clone()), Json(input)),
    )
    .await?;
    Ok(finished.id)
}

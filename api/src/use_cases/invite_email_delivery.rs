use crate::after_commit::Wakeup;
use crate::background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness};
use crate::{
    auth::tokens::{generate_repository_invite_token, random_token},
    error::ApiError,
    http::origins::public_app_origin,
    invite_mailer::{InviteEmailMessage, InviteEmailOutcome},
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::repository_collaboration::publish_committed_mutation,
};
use scope_domain::{
    repo_invite_email::InviteEmailAttempt,
    repository::{RepoRecord, collaboration::RepositoryInvite},
};
use scope_postgres::error::PostgresErrorKind;
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_secs(15);
const BATCH_SIZE: u64 = 20;

const CLAIM_LEASE_SECS: u64 = 120;

type Clock<'a> = &'a (dyn Fn() -> Result<u64, ApiError> + Sync);

pub(crate) async fn deliver_due_invite_emails(
    state: &AppState,
    current_time: Clock<'_>,
) -> Result<usize, ApiError> {
    let claim_token = random_token("invite_email_claim_", "failed to generate claim token")?;
    let now = current_time()?;
    let claimed = state
        .metadata
        .repositories()
        .claim_due_repository_invite_emails(&claim_token, now, now + CLAIM_LEASE_SECS, BATCH_SIZE)
        .await?;
    for email_id in &claimed {
        if let Err(error) = deliver_invite_email(state, email_id, &claim_token, current_time).await
        {
            tracing::warn!(
                %email_id,
                error = %error.operator_diagnostic(),
                "invite email attempt could not be recorded; its claim will lapse"
            );
        }
    }
    Ok(claimed.len())
}

async fn deliver_invite_email(
    state: &AppState,
    email_id: &str,
    claim_token: &str,
    current_time: Clock<'_>,
) -> Result<(), ApiError> {
    let outcome = match send_invite_email(state, email_id, claim_token, current_time).await {
        Ok(Some(outcome)) => outcome,
        Ok(None) => return Ok(()),
        Err(error) => InviteEmailOutcome {
            attempt: InviteEmailAttempt::Retryable(error.into_operator_diagnostic()),
            provider_message_id: None,
        },
    };
    if let Some(settled) = state
        .metadata
        .repositories()
        .record_repository_invite_email_attempt(
            email_id,
            claim_token,
            outcome.attempt,
            outcome.provider_message_id,
            current_time()?,
        )
        .await?
    {
        publish_committed_mutation(state, settled, RepoChangeReason::InviteUpdated).await;
    }
    Ok(())
}

async fn send_invite_email(
    state: &AppState,
    email_id: &str,
    claim_token: &str,
    current_time: Clock<'_>,
) -> Result<Option<InviteEmailOutcome>, ApiError> {
    let repositories = state.metadata.repositories();
    let now = current_time()?;
    let (secret, link_hash) = generate_repository_invite_token()?;
    let issued = match repositories
        .issue_repository_invite_email_link(email_id, claim_token, link_hash, now)
        .await
    {
        Ok(Some(issued)) => issued,
        Ok(None) => return Ok(None),
        Err(error) if error.kind == PostgresErrorKind::Conflict => {
            return Ok(Some(InviteEmailOutcome {
                attempt: InviteEmailAttempt::Refused(error.message),
                provider_message_id: None,
            }));
        }
        Err(error) => return Err(error.into()),
    };
    let delivery = publish_committed_mutation(state, issued, RepoChangeReason::InviteUpdated).await;
    let inviter = repositories
        .user(&delivery.invite.invited_by_user_id)
        .await?;
    let message = invite_email_message(
        email_id,
        &delivery.record,
        &delivery.invite,
        &inviter.email,
        &secret,
        now,
    )?;
    Ok(Some(state.invite_mailer.send(&message).await))
}

fn invite_email_message(
    email_id: &str,
    repo: &RepoRecord,
    invite: &RepositoryInvite,
    inviter_email: &str,
    secret: &str,
    now: u64,
) -> Result<InviteEmailMessage, ApiError> {
    let origin = public_app_origin("building repository invite email")?;
    let origin = origin.trim_end_matches('/');
    let link = format!("{origin}/invites/{secret}");
    let brand_image = format!("{origin}/brand/contour-v1/scope-email.png");
    let owner = &repo.owner_handle;
    let repository = format!("{owner}/{}", repo.name);
    let push = if invite.permissions.can_push {
        " You'll also be able to push changes."
    } else {
        ""
    };
    let access =
        format!("You'll be able to read private files and take part in maintainer reviews.{push}");
    let expiry = match invite.expires_at_unix.saturating_sub(now) / (24 * 60 * 60) {
        0 => "in less than a day".to_string(),
        1 => "in 1 day".to_string(),
        days => format!("in {days} days"),
    };
    let footer = format!(
        "This invitation is for {}. Sign in or create an account with that email. \
         It expires {expiry}. If you weren't expecting it, you can ignore it. \
         Nothing changes until you accept.",
        invite.invited_email
    );
    Ok(InviteEmailMessage {
        idempotency_key: email_id.to_string(),
        to: invite.invited_email.clone(),
        reply_to: inviter_email.to_string(),
        subject: format!("@{owner} invited you to {repository}"),
        text: format!(
            "@{owner} invited you to become a member of {repository} on Scope.\n\n\
             {access}\n\nView invitation: {link}\n\n{footer}\n"
        ),
        html: format!(
            "<p style=\"margin:0 0 24px;padding:16px;background-color:#f4f2ec\">\
             <img src=\"{brand_image}\" alt=\"Scope\" width=\"94\" height=\"24\" \
             style=\"display:block;border:0;color:#24231f;font-family:Arial,sans-serif;font-size:20px\"></p>\
             <p>@{owner} invited you to become a member of <strong>{repository}</strong> on Scope.</p>\
             <p>{access}</p>\
             <p><a href=\"{link}\">View invitation</a></p>\
             <p style=\"color:#666;font-size:13px\">{footer}</p>",
            owner = escape_html(owner),
            brand_image = escape_html(&brand_image),
            repository = escape_html(&repository),
            access = escape_html(&access),
            footer = escape_html(&footer),
        ),
    })
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

impl BackgroundWork {
    pub(crate) fn start_invite_email_delivery(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "invite email delivery pass",
                cadence: Cadence::AfterPass {
                    delay: POLL_INTERVAL,
                    wakeup: Some(Wakeup::InviteEmails),
                },
                readiness: Readiness::SchemaRequired,
            },
            |state| async move { deliver_due_invite_emails(&state, &unix_now).await },
        );
    }
}

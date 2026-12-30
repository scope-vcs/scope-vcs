use super::{Decision, PolicyMode, ReviewCommand, escaped};
use crate::{
    api::{self, CreateVisibilityRequest, VisibilityClient, VisibilityRequestResponse},
    context::{discover_optional, resolve_repository, select_scope_remote},
    error::CliError,
    execution,
    git_repo::{GitSnapshot, discover_git_repo},
    layout::preview_url,
    login::session_from_cache_or_browser,
    repo_config::{DIVERGED_VISIBILITY, load_synced_worktree_scope_repo_config},
    request::require_confirmation,
};
use anyhow::Result;
use serde_json::json;

fn with_client(
    remote: Option<&str>,
    action: impl FnOnce(&VisibilityClient<'_>, &str) -> Result<()>,
) -> Result<()> {
    let url = api::api_url()?;
    let client = api::http_client(&url)?;
    let checkout = discover_optional()?
        .map(|repo| GitSnapshot::read(&repo))
        .transpose()?;
    let target = resolve_repository(checkout.as_ref(), &url, remote)?;
    let session = session_from_cache_or_browser(&client, &url)?;
    let service = VisibilityClient {
        api: session.api(),
        target: &target,
    };
    let name = format!("{}/{}", target.owner, target.repo);
    action(&service, &name)
}

pub(super) fn inspect(remote: Option<&str>, id: String) -> Result<()> {
    with_client(remote, |service, name| {
        let request = detail(service, &id)?;
        execution::emit("visibility.show", &request, review(name, &request))
    })
}

pub(super) fn run(remote: Option<&str>, command: ReviewCommand) -> Result<()> {
    with_client(remote, |service, name| match command {
        ReviewCommand::List { before } => {
            let page = service.read(None, before.as_deref())?;
            let mut lines = vec![format!("Visibility requests for {name}")];
            for item in &page.requests {
                lines.push(format!(
                    "{} · {}{} · @{} · {}",
                    escaped(&item.id),
                    escaped(&item.status),
                    if item.stale { " (outdated)" } else { "" },
                    escaped(&item.author),
                    escaped(&item.reason)
                ));
            }
            if let Some(cursor) = &page.next_before {
                lines.push(format!(
                    "More requests available with --before {}",
                    escaped(cursor)
                ));
            }
            execution::emit("visibility.list", &page, lines)
        }
        ReviewCommand::Policy { mode, yes } => {
            let required = mode.map(|mode| matches!(mode, PolicyMode::Independent));
            if let Some(enabled) = required {
                require_confirmation(
                    &format!(
                        "{} for {name}? A policy change invalidates pending approvals.",
                        policy_label(enabled)
                    ),
                    yes,
                )?;
            }
            let policy = service.policy(required)?;
            execution::emit(
                "visibility.policy",
                &policy,
                vec![format!(
                    "{name} · {}",
                    policy_label(policy.require_independent_review)
                )],
            )
        }
        ReviewCommand::Approve(args) => decide(service, name, args, true),
        ReviewCommand::Decline(args) => decide(service, name, args, false),
    })
}

fn policy_label(independent: bool) -> &'static str {
    if independent {
        "Require a different authorized reviewer"
    } else {
        "Allow direct publishing by authorized users"
    }
}

fn detail(service: &VisibilityClient<'_>, id: &str) -> Result<VisibilityRequestResponse> {
    service
        .read(Some(id), None)?
        .detail
        .filter(|r| r.id == id)
        .ok_or_else(|| CliError::conflict("Visibility request not found").into())
}

fn decide(service: &VisibilityClient<'_>, name: &str, args: Decision, approve: bool) -> Result<()> {
    let request = detail(service, &args.id)?;
    let action = if approve {
        "Approve and apply"
    } else {
        "Decline"
    };
    let mut lines = review(name, &request);
    lines.push(format!("{action} {} in {name}?", escaped(&args.id)));
    require_confirmation(&lines.join("\n"), args.yes)?;
    receipt(
        if approve {
            "visibility.approve"
        } else {
            "visibility.decline"
        },
        service.decide(&args.id, approve)?,
    )
}

fn receipt(command: &'static str, request: VisibilityRequestResponse) -> Result<()> {
    let mut lines = vec![format!(
        "{} · {}",
        escaped(&request.id),
        escaped(&request.status)
    )];
    if request.status == "approved" {
        lines.push("Run scope pull to sync rules. If history was rebuilt, save local work and clone again.".into());
    }
    execution::emit(command, &request, lines)
}

pub(super) enum Draft {
    Preview,
    Request,
    Publish(Option<String>),
}

pub(super) fn draft(remote: Option<&str>, reason: String, action: Draft) -> Result<()> {
    if reason.trim().is_empty() {
        return Err(CliError::usage("Explain the visibility change with --reason").into());
    }
    let repo = discover_git_repo("scope visibility")?;
    let local = load_synced_worktree_scope_repo_config(&repo.root)?;
    let api_url = api::api_url()?;
    let target = select_scope_remote(
        &GitSnapshot::read(&repo)?,
        &api_url,
        remote,
        Some(local.config.views()),
    )?;
    let client = api::http_client(&api_url)?;
    let session = session_from_cache_or_browser(&client, &api_url)?;
    let api = session.api();
    let server = api::get_repo_config(api, &target.owner, &target.repo)?;
    if server.config == local.config {
        return Err(CliError::usage(
            "These rules are already live. Run scope pull to refresh your sync base.",
        )
        .into());
    }
    if server.config_hash != local.base_hash {
        return Err(CliError::conflict(DIVERGED_VISIBILITY).into());
    }
    let mut proposed = server.config;
    proposed.files.clone_from(&local.config.files);
    if proposed != local.config {
        return Err(CliError::usage(
            "A visibility request can only change file rules and the default zone. Restore other local configuration edits first.",
        ).into());
    }
    let service = VisibilityClient {
        api,
        target: &target,
    };
    let body = CreateVisibilityRequest {
        config_hash: local.base_hash,
        files: proposed.files.into(),
        reason,
    };
    let name = format!("{}/{}", target.owner, target.repo);
    let expected = match action {
        Draft::Request => {
            let mut url = reqwest::Url::parse(&preview_url(
                &api_url,
                &[&target.owner, &target.repo, "settings"],
                "section=visibility",
            )?)?;
            let request = service.propose(&body, None)?;
            url.query_pairs_mut()
                .append_pair("visibility_id", &request.id);
            return execution::emit(
                "visibility.request",
                &json!({"request":request,"url":url.as_str()}),
                vec![
                    format!(
                        "Live access is unchanged. Review {} affected paths with scope visibility show {}",
                        request.changes.len(),
                        escaped(&request.id)
                    ),
                    url.to_string(),
                ],
            );
        }
        Draft::Publish(Some(expected)) => expected,
        Draft::Preview | Draft::Publish(None) => {
            let preview = service.preview(&body)?;
            let mut lines = vec![format!("Visibility changes for {name}")];
            impact(
                &mut lines,
                &preview.before,
                &preview.after,
                &preview.changes,
            );
            let guidance = "Direct publishing unavailable. Use scope visibility request --reason <reason> for another reviewer.";
            if matches!(action, Draft::Preview) {
                lines.push(format!("Preview {}", escaped(&preview.preview_id)));
                lines.push(
                    if preview.can_publish {
                        "No changes made. Ask the user to confirm this preview before publishing."
                    } else {
                        guidance
                    }
                    .into(),
                );
                return execution::emit("visibility.preview", &preview, lines);
            }
            if !preview.can_publish {
                return Err(CliError::conflict(guidance).into());
            }
            if execution::json() || !execution::interactive() {
                return Err(CliError::usage("Run scope visibility preview and ask the user to confirm, then publish with --yes --expected-preview <preview_id>.").into());
            }
            lines.push(format!("Publish these rules to {name}?"));
            require_confirmation(&lines.join("\n"), false)?;
            preview.preview_id
        }
    };
    let request = service.propose(&body, Some(&expected))?;
    let result = service.decide(&request.id, true).map_err(|err| {
        CliError::with_recovery(
            crate::error::response(&err),
            json!({
                "request_id": request.id,
                "recovery": "Check the decision before retrying approval.",
                "recovery_commands": [["scope", "--repo", name, "visibility", "show", request.id]]
            }),
        )
    })?;
    receipt("visibility.publish", result)
}

fn review(name: &str, request: &VisibilityRequestResponse) -> Vec<String> {
    let mut lines = vec![format!(
        "{name} · {} · {} · @{} · {}",
        escaped(&request.id),
        escaped(&request.status),
        escaped(&request.author),
        escaped(&request.reason)
    )];
    impact(
        &mut lines,
        &request.before,
        &request.after,
        &request.changes,
    );
    if request.stale {
        lines.push("Outdated. Open a new request to review the latest impact.".into());
    }
    if request.needs_another_reviewer {
        lines.push("A different authorized user must approve this request.".into());
    }
    lines
}

fn impact(
    lines: &mut Vec<String>,
    before: &api::RepoConfigFiles,
    after: &api::RepoConfigFiles,
    changes: &[api::VisibilityPathChange],
) {
    for (label, files) in [("Before", before), ("After", after)] {
        lines.push(format!("{label} · default {}", files.default.as_str()));
        for rule in &files.rules {
            lines.push(format!(
                "  {} → {}",
                escaped(&rule.path),
                rule.zone.as_str()
            ));
        }
    }
    lines.push(format!(
        "{} affected paths. Rules also apply to future files.",
        changes.len()
    ));
    for change in changes {
        let mut line = format!(
            "{} · {} → {}",
            escaped(&change.path),
            change.before_zone.as_str(),
            change.after_zone.as_str()
        );
        if change.history_only {
            line.push_str(" · deleted, history removed only");
        }
        for (label, views) in [("gains", &change.gained), ("loses", &change.lost)] {
            for view in views {
                line.push_str(&format!(" · {} {label} access", escaped(view)));
            }
        }
        lines.push(line);
    }
    if !changes.is_empty() {
        lines.push("Only current files move. Earlier versions leave the original zone. Existing copies remain. A new clone or request revision may be needed.".into());
    }
}

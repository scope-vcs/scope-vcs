use crate::{
    api::{ApiSession, AuthenticatedSession, get_repo},
    auth::cached_cli_session,
    error::CliError,
    execution::emit,
    local_dependency_analysis::analyze_workspace,
    native_vcs::{
        CheckoutReport, LocalPolicyBlocked, NativeRemote, ViewDefinitionsChanged, Workspace,
        add_is_cached, add_workspace, list_workspaces, native_http_client, push_workspace,
        status_lines, store_base, sync_workspace, workspace_status,
    },
    progress::CancellationToken,
    repository_views::{reader_repo_config, reads_full_view},
};
use anyhow::Context;
use clap::{Parser, Subcommand};
use reqwest::blocking::Client;
use scope_dependency_analyzer::SnapshotManifest;
use scope_domain::views::ViewId;
use std::path::{Path, PathBuf};

#[derive(Debug, Parser)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    pub command: WorkspaceCommand,
}

#[derive(Debug, Subcommand)]
pub enum WorkspaceCommand {
    #[command(about = "List the native workspaces that share this repository's local store")]
    List,
    #[command(about = "Materialize another view into a new directory from the shared store")]
    Add {
        directory: PathBuf,
        #[arg(long, value_parser = crate::view::parse_view_id, help = "View to materialize")]
        view: ViewId,
    },
    #[command(about = "Show local edits, protected paths, and cross-zone dependency leaks")]
    Status,
    #[command(about = "Fetch new changes for this view in one round trip and update files")]
    Sync,
    #[command(
        about = "Forget a pending local push after checking server history. Leaves files and server changes intact"
    )]
    AbandonPush {
        #[arg(
            long,
            help = "Confirm that you checked the outcome in repository history"
        )]
        yes: bool,
    },
    #[command(
        about = "Publish local edits to main through this workspace's view",
        long_about = "Publish local edits to main through this workspace's view. If a push was interrupted, run this command again with the same account. Scope recovers the original push first and leaves later edits for a separate push. Upload tickets last 15 minutes. The server keeps committed results for 24 hours."
    )]
    Push {
        #[arg(long, short, help = "Change message")]
        message: String,
    },
}

pub(crate) struct Connected {
    pub(crate) client: Client,
    pub(crate) api_url: String,
    pub(crate) session: AuthenticatedSession,
}

impl Connected {
    pub(crate) fn sign_in(api_url: &str) -> anyhow::Result<Self> {
        let client = native_http_client()?;
        let Some(session) = cached_cli_session(&client, api_url)? else {
            return Err(CliError::authentication("not signed in; run scope login").into());
        };
        Ok(Self {
            client,
            api_url: api_url.to_string(),
            session,
        })
    }

    pub(crate) fn remote(&self, owner: &str, repo: &str) -> NativeRemote<'_> {
        NativeRemote::new(
            ApiSession::new(
                &self.client,
                &self.api_url,
                self.session.credentials.bearer(),
            ),
            owner,
            repo,
        )
    }
}

pub fn run(args: WorkspaceArgs) -> anyhow::Result<()> {
    let cwd = std::env::current_dir().context("read the current directory")?;
    let mut workspace = Workspace::discover(&cwd, &store_base()?)?;
    match args.command {
        WorkspaceCommand::List => {
            let listed = list_workspaces(&workspace)?;
            let lines = listed
                .iter()
                .map(|entry| {
                    format!(
                        "{} {} [{}]{}",
                        if entry.current { "*" } else { " " },
                        entry.workspace.path.display(),
                        entry.workspace.view,
                        if entry.present { "" } else { " (missing)" }
                    )
                })
                .collect();
            emit("workspace.list", &listed, lines)
        }
        WorkspaceCommand::Add { directory, view } => {
            let report = if add_is_cached(&workspace, &view)? {
                add_workspace(None, &workspace, &directory, &view)?
            } else {
                let connected = Connected::sign_in(&workspace.marker.api_url)?;
                let remote = connected.remote(&workspace.marker.owner, &workspace.marker.repo);
                add_workspace(Some(&remote), &workspace, &directory, &view)?
            };
            emit("workspace.add", &report, checkout_lines("Added", &report))
        }
        WorkspaceCommand::Status => {
            let analyze = |root: &Path, manifest: &SnapshotManifest| {
                analyze_workspace(root, manifest, &CancellationToken::new())
            };
            let report = workspace_status(&mut workspace, &analyze)?;
            let lines = status_lines(&report);
            emit("workspace.status", &report, lines)
        }
        WorkspaceCommand::AbandonPush { yes } => {
            if !yes {
                return Err(CliError::usage("Check the push outcome in repository history first, then pass --yes to forget the pending attempt").into());
            }
            workspace.marker.abandon_push(&workspace.root)?;
            emit(
                "workspace.abandon-push",
                &serde_json::json!({"abandoned":true}),
                vec![
                    "Forgot the local attempt. Run scope workspace sync before pushing again."
                        .to_owned(),
                ],
            )
        }
        WorkspaceCommand::Sync => {
            workspace.marker.require_no_pending_push()?;
            let connected = Connected::sign_in(&workspace.marker.api_url)?;
            let remote = connected.remote(&workspace.marker.owner, &workspace.marker.repo);
            let report = match sync_workspace(&remote, &mut workspace) {
                Ok(report) => report,
                Err(error) if error.is::<ViewDefinitionsChanged>() => {
                    refresh_workspace_config(&connected, &mut workspace)?;
                    sync_workspace(&remote, &mut workspace)?
                }
                Err(error) => return Err(error),
            };
            let lines = vec![format!(
                "Synced {}: {} written, {} removed, {} unchanged",
                workspace.root.display(),
                report.written.len(),
                report.removed.len(),
                report.unchanged
            )];
            emit("workspace.sync", &report, lines)
        }
        WorkspaceCommand::Push { message } => {
            workspace.marker.require_finished_sync()?;
            let connected = Connected::sign_in(&workspace.marker.api_url)?;
            let remote = connected.remote(&workspace.marker.owner, &workspace.marker.repo);
            let report = match push_workspace(
                &remote,
                &mut workspace,
                &connected.session.user.id,
                &message,
            ) {
                Ok(report) => report,
                Err(error) if error.is::<LocalPolicyBlocked>() => {
                    let authoritative = refresh_workspace_config(&connected, &mut workspace)?;
                    if !authoritative {
                        workspace.labels_authoritative = false;
                    }
                    push_workspace(
                        &remote,
                        &mut workspace,
                        &connected.session.user.id,
                        &message,
                    )
                    .map_err(|retry_error| {
                        match retry_error.downcast::<LocalPolicyBlocked>() {
                            Ok(blocked) => CliError::usage(blocked.0).into(),
                            Err(other) => other,
                        }
                    })?
                }
                Err(error) => return Err(error),
            };
            let lines = vec![format!(
                "{} change {} ({} operations, {} objects uploaded)",
                if report.recovered {
                    "Recovered pending"
                } else {
                    "Pushed"
                },
                report.change_id,
                report.operations,
                report.uploaded_objects.len()
            )];
            emit("workspace.push", &report, lines)
        }
    }
}

fn refresh_workspace_config(
    connected: &Connected,
    workspace: &mut Workspace,
) -> anyhow::Result<bool> {
    let api = connected.session.api();
    let summary = get_repo(api, &workspace.marker.owner, &workspace.marker.repo)?;
    let config = reader_repo_config(
        api,
        &workspace.marker.owner,
        &workspace.marker.repo,
        &summary,
    )?;
    let authoritative = reads_full_view(&summary)?;
    workspace.config = workspace
        .store
        .refresh_repo_config(&config, authoritative)?;
    workspace.labels_authoritative = workspace.store.labels_authoritative()?;
    Ok(authoritative)
}

pub(crate) fn checkout_lines(verb: &str, report: &CheckoutReport) -> Vec<String> {
    vec![format!(
        "{verb} {} ({} view, {} files) at {}",
        report.repository,
        report.view,
        report.files,
        report.directory.display()
    )]
}

use crate::{
    api,
    context::{discover_optional, resolve_repository},
    display::terminal_text,
    error::CliError,
    execution,
    git_repo::GitSnapshot,
    layout::{preview_url, read_text},
    login::session_from_cache_or_browser,
};
use clap::{Args, Subcommand};
use scope_api_contract::{HOME_GUIDE, MAX_HOME_BYTES, PublishHome, validate_home};
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum Command {
    #[command(about = "Print the home layout guide and supported components offline")]
    Components,
    #[command(about = "Check index.html offline")]
    Validate { directory: PathBuf },
    #[command(
        about = "Check index.html and print a local preview link without uploading it. Set SCOPE_APP_ORIGIN if the web app and API use different origins."
    )]
    Preview {
        directory: PathBuf,
        #[command(flatten)]
        target: TargetArgs,
    },
    #[command(
        about = "Show the current home version (personal by default). Use --json for the source"
    )]
    Show(TargetArgs),
    #[command(about = "Publish index.html against the version from show or preview")]
    Publish {
        directory: PathBuf,
        #[command(flatten)]
        write: WriteArgs,
    },
    #[command(about = "Clear the selected home against the version from show or preview")]
    Clear(WriteArgs),
}

#[derive(Args)]
pub struct TargetArgs {
    #[arg(long, help = "Select a Scope remote in this checkout")]
    remote: Option<String>,
    #[arg(long, conflicts_with = "repository", help = "Use your personal home")]
    personal: bool,
    #[arg(long, help = "Use the shared repository home")]
    repository: bool,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("home_target").required(true).args(["personal", "repository"])))]
pub struct WriteArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(long, help = "Version reported by show or preview for the same target")]
    expected_version: u64,
}

impl WriteArgs {
    fn body(self, html: Option<String>) -> (TargetArgs, PublishHome) {
        (
            self.target,
            PublishHome {
                expected_version: self.expected_version,
                html,
            },
        )
    }
}

fn load(directory: &Path) -> anyhow::Result<String> {
    let html = read_text(&directory.join("index.html"), MAX_HOME_BYTES)?;
    validate_home(&html).map_err(|error| CliError::usage(terminal_text(&error)))?;
    Ok(html)
}

pub fn run(command: Command) -> anyhow::Result<()> {
    let (name, args, body, preview) = match command {
        Command::Components => {
            return execution::emit(
                "home.components",
                &json!({"guide": HOME_GUIDE}),
                vec![HOME_GUIDE.to_owned()],
            );
        }
        Command::Validate { directory } => {
            let bytes = load(&directory)?.len();
            return execution::emit(
                "home.validate",
                &json!({"valid": true, "index_bytes": bytes}),
                vec![format!("Valid home layout, index.html ({bytes} bytes)")],
            );
        }
        Command::Preview { directory, target } => {
            let bytes = load(&directory)?.len();
            ("home.preview", target, None, Some((directory, bytes)))
        }
        Command::Show(target) => ("home.show", target, None, None),
        Command::Publish { directory, write } => {
            let (target, body) = write.body(Some(load(&directory)?));
            ("home.publish", target, Some(body), None)
        }
        Command::Clear(write) => {
            let (target, body) = write.body(None);
            ("home.clear", target, Some(body), None)
        }
    };
    let checkout = discover_optional()?
        .map(|repo| GitSnapshot::read(&repo))
        .transpose()?;
    let api_url = api::api_url()?;
    let remote = resolve_repository(checkout.as_ref(), &api_url, args.remote.as_deref())?;
    let target = if args.repository {
        "repository"
    } else {
        "personal"
    };
    let client = api::http_client(&api_url)?;
    let session = session_from_cache_or_browser(&client, &api_url)?;
    let response = match &body {
        Some(body) => api::publish_home(session.api(), &remote.owner, &remote.repo, target, body)?,
        None => api::get_home(session.api(), &remote.owner, &remote.repo, target)?,
    };
    let repo = format!("{}/{}", remote.owner, remote.repo);
    let version = response.version;
    let guard = format!("--{target} --expected-version {version}");
    if let Some((directory, bytes)) = preview {
        let url = preview_url(&api_url, &[&remote.owner, &remote.repo], "preview=home")?;
        let file = terminal_text(&directory.join("index.html").display().to_string());
        return execution::emit(
            name,
            &json!({
                "repo": repo, "target": target,
                "response": {"url": url, "version": version, "index_bytes": bytes},
            }),
            vec![
                format!("index.html ({bytes} bytes)"),
                guard,
                format!("Open {url} and select {file} to preview locally."),
            ],
        );
    }
    let status = match (body.is_some(), response.html.is_some()) {
        (true, true) => "Published",
        (true, false) => "Cleared",
        (false, true) => "Current",
        (false, false) => "No",
    };
    let mut lines = vec![format!(
        "{status} {target} home for {}",
        terminal_text(&repo)
    )];
    if let Some(html) = &response.html {
        lines.push(format!("index.html ({} bytes)", html.len()));
    }
    lines.push(guard);
    execution::emit(
        name,
        &json!({"repo": repo, "target": target, "response": response}),
        lines,
    )
}

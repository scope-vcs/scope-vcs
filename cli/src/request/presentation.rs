use super::{
    ApiSession, GitRepo, RequestArgs, RequestCommand, RequestCommandOutcome, RequestTarget,
    RequestTargetArgs, TargetResponse, api_target, load_context_and_request_id,
};
use crate::{
    api::{get_request_presentation, publish_request_presentation},
    display::terminal_text,
    error::CliError,
};
use clap::{Args, Subcommand};
use scope_api_contract::{
    MAX_PRESENTATION_DEMO_BYTES, MAX_PRESENTATION_DEMOS, MAX_PRESENTATION_HTML_BYTES,
    PublishRequestPresentation, REQUEST_PRESENTATION_GUIDE, RequestPresentation,
    RequestPresentationResponse, validate_request_presentation,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub(super) enum Command {
    #[command(about = "Print the layout guide, native components and demo limits offline")]
    Components,
    #[command(about = "Check index.html and sibling demo files offline")]
    Validate { directory: PathBuf },
    #[command(
        about = "Validate locally and print the Scope preview link without uploading files. Set SCOPE_APP_ORIGIN if the web app and API use different origins."
    )]
    Preview {
        directory: PathBuf,
        #[command(flatten)]
        target: RequestTargetArgs,
    },
    #[command(about = "Show the current version and revision. Use --json for the full source")]
    Show(RequestTargetArgs),
    #[command(
        about = "Publish index.html and its demos against the version and revision from show"
    )]
    Publish {
        directory: PathBuf,
        #[command(flatten)]
        write: WriteArgs,
    },
    #[command(about = "Remove the presentation against the version and revision from show")]
    Clear(WriteArgs),
}

#[derive(Args)]
pub(super) struct WriteArgs {
    #[command(flatten)]
    target: RequestTargetArgs,
    #[arg(long, help = "Presentation version reported by show or preview")]
    expected_version: u64,
    #[arg(
        long,
        help = "Request revision ID reported by show or preview, or \"none\" before the first push"
    )]
    expected_revision: String,
}

impl RequestArgs {
    pub fn offline_outcome(&self) -> anyhow::Result<Option<RequestCommandOutcome>> {
        let RequestCommand::Presentation(command) = &self.command else {
            return Ok(None);
        };
        match command {
            Command::Components => Ok(Some(RequestCommandOutcome::new(
                "request.presentation.components",
                serde_json::json!({"guide": REQUEST_PRESENTATION_GUIDE}),
                vec![REQUEST_PRESENTATION_GUIDE.to_owned()],
            ))),
            Command::Validate { directory } => {
                let summary = Summary::new(&load(directory)?);
                let mut lines = vec!["Valid presentation".to_owned()];
                lines.extend(summary.lines());
                Ok(Some(RequestCommandOutcome::new(
                    "request.presentation.validate",
                    summary,
                    lines,
                )))
            }
            Command::Preview { .. }
            | Command::Show(_)
            | Command::Publish { .. }
            | Command::Clear(_) => Ok(None),
        }
    }
}

pub(super) fn run(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    command: Command,
) -> anyhow::Result<RequestCommandOutcome> {
    let (name, target, body) = match command {
        Command::Components | Command::Validate { .. } => unreachable!("handled offline"),
        Command::Preview { directory, target } => {
            let summary = Summary::new(&load(&directory)?);
            let (context, request_id) =
                load_context_and_request_id(git_repo, api, target.remote, target.request)?;
            let target = api_target(&context, &request_id);
            let url = preview_url(api.base_url, target)?;
            let current = get_request_presentation(api, target)?;
            let mut lines = summary.lines();
            lines.push(guards(&current));
            lines.push(format!(
                "Open {url} and select the listed files from {} to preview locally.",
                terminal_text(&directory.display().to_string())
            ));
            return Ok(RequestCommandOutcome::new(
                "request.presentation.preview",
                TargetResponse {
                    repo: context.repo,
                    request_id,
                    response: serde_json::json!({
                        "url": url, "bundle": summary,
                        "version": current.version, "revision_id": current.revision_id,
                    }),
                },
                lines,
            ));
        }
        Command::Show(target) => ("request.presentation.show", target, None),
        Command::Publish { directory, write } => {
            let (target, body) = write.body(Some(load(&directory)?));
            ("request.presentation.publish", target, Some(body))
        }
        Command::Clear(write) => {
            let (target, body) = write.body(None);
            ("request.presentation.clear", target, Some(body))
        }
    };
    let (context, request_id) =
        load_context_and_request_id(git_repo, api, target.remote, target.request)?;
    let target = api_target(&context, &request_id);
    let response = match &body {
        Some(body) => publish_request_presentation(api, target, body)?,
        None => get_request_presentation(api, target)?,
    };
    let status = match (body.is_some(), response.presentation.is_some()) {
        (true, true) => "Published presentation",
        (true, false) => "Cleared presentation",
        (false, true) => "Presentation",
        (false, false) => "No presentation",
    };
    let mut lines = vec![format!("{status} for {}", terminal_text(&request_id))];
    if let Some(bundle) = &response.presentation {
        lines.extend(Summary::new(bundle).lines());
    }
    lines.push(guards(&response));
    Ok(RequestCommandOutcome::new(
        name,
        TargetResponse {
            repo: context.repo,
            request_id,
            response,
        },
        lines,
    ))
}

impl WriteArgs {
    fn body(
        self,
        presentation: Option<RequestPresentation>,
    ) -> (RequestTargetArgs, PublishRequestPresentation) {
        (
            self.target,
            PublishRequestPresentation {
                expected_version: self.expected_version,
                expected_revision_id: (self.expected_revision != "none")
                    .then_some(self.expected_revision),
                presentation,
            },
        )
    }
}

fn guards(response: &RequestPresentationResponse) -> String {
    format!(
        "--expected-version {} --expected-revision {}",
        response.version,
        terminal_text(response.revision_id.as_deref().unwrap_or("none"))
    )
}

fn preview_url(api_url: &str, target: RequestTarget<'_>) -> anyhow::Result<String> {
    let origin = std::env::var("SCOPE_APP_ORIGIN")
        .or_else(|_| std::env::var("SCOPE_DEV_TAILNET_WEB_ORIGIN"))
        .unwrap_or_else(|_| match api_url {
            crate::api::DEFAULT_API_URL => "https://scopevcs.com".to_owned(),
            other => other.to_owned(),
        });
    crate::context::validate_api_url(&origin)?;
    let mut url = reqwest::Url::parse(&origin)?;
    url.path_segments_mut()
        .map_err(|_| CliError::usage("Invalid SCOPE_APP_ORIGIN"))?
        .clear()
        .extend([target.owner, target.repo, "requests", target.request_id]);
    url.set_query(Some("preview=presentation"));
    Ok(url.into())
}

#[derive(Serialize)]
struct Summary {
    index_bytes: usize,
    demo_bytes: BTreeMap<String, usize>,
}

impl Summary {
    fn new(bundle: &RequestPresentation) -> Self {
        Self {
            index_bytes: bundle.html.len(),
            demo_bytes: bundle
                .demos
                .iter()
                .map(|(name, html)| (name.clone(), html.len()))
                .collect(),
        }
    }

    fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("index.html ({} bytes)", self.index_bytes)];
        for (name, bytes) in &self.demo_bytes {
            lines.push(format!("{}.html ({bytes} bytes)", terminal_text(name)));
        }
        lines
    }
}

fn load(directory: &Path) -> anyhow::Result<RequestPresentation> {
    let html = read_html(&directory.join("index.html"), MAX_PRESENTATION_HTML_BYTES)?;
    let mut demos = BTreeMap::new();
    let mut remaining = MAX_PRESENTATION_DEMO_BYTES;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "html") || path.ends_with("index.html") {
            continue;
        }
        if demos.len() >= MAX_PRESENTATION_DEMOS {
            return Err(
                CliError::usage(format!("Use at most {MAX_PRESENTATION_DEMOS} demos")).into(),
            );
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| CliError::usage("Demo file names must be UTF-8"))?;
        let demo = read_html(&path, remaining)?;
        remaining -= demo.len();
        demos.insert(name.to_owned(), demo);
    }
    let bundle = RequestPresentation { html, demos };
    validate_request_presentation(&bundle)
        .map_err(|error| CliError::usage(terminal_text(&error)))?;
    Ok(bundle)
}

fn read_html(path: &Path, limit: usize) -> anyhow::Result<String> {
    let label = terminal_text(&path.display().to_string());
    let failed = |error| CliError::usage(format!("Cannot read {label}: {error}"));
    if !fs::symlink_metadata(path).map_err(failed)?.is_file() {
        return Err(CliError::usage(format!("{label} must be a regular file, not a link")).into());
    }
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut html = Vec::new();
    options
        .open(path)
        .map_err(failed)?
        .take(limit as u64 + 1)
        .read_to_end(&mut html)
        .map_err(failed)?;
    if html.len() > limit {
        return Err(CliError::payload_too_large(format!(
            "{label} exceeds the remaining {limit} bytes"
        ))
        .into());
    }
    String::from_utf8(html).map_err(|_| CliError::usage(format!("{label} must be UTF-8")).into())
}

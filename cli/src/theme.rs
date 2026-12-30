use crate::{
    api::{self, AuthenticatedSession},
    context::{discover_optional, resolve_repository},
    display::terminal_text,
    error::CliError,
    execution,
    git_repo::GitSnapshot,
    git_transport::ScopeRemote,
    layout::{preview_url, read_text},
    login::session_from_cache_or_browser,
};
use clap::{Args, Subcommand};
use scope_api_contract::{
    MAX_THEME_BYTES, PublishTheme, THEME_SCHEMA, ThemeResponse, resolve_theme, routes,
    validate_account_theme, validate_theme,
};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub enum Command {
    #[command(about = "Print the full theme catalogue and JSON authoring guide offline")]
    Schema,
    #[command(about = "List presets, palettes, and individual theme choices offline")]
    List,
    #[command(about = "Show the saved theme and version (account by default)")]
    Show {
        #[command(flatten)]
        target: TargetArgs,
        #[arg(
            long,
            help = "Show effective settings, including all layers for a repository"
        )]
        resolved: bool,
    },
    #[command(about = "Write raw theme JSON to stdout, or {} if unset (account by default)")]
    Export(TargetArgs),
    #[command(about = "Check a theme offline (account rules by default)")]
    Validate {
        file: PathBuf,
        #[command(flatten)]
        target: TargetArgs,
    },
    #[command(
        about = "Check a file and print a settings link for local preview without uploading. Set SCOPE_APP_ORIGIN if the web app and API use different origins."
    )]
    #[command(group(required_target()))]
    Preview {
        file: PathBuf,
        #[command(flatten)]
        target: TargetArgs,
    },
    #[command(about = "Publish a theme against the version from show or preview")]
    Publish {
        file: PathBuf,
        #[command(flatten)]
        write: WriteArgs,
    },
    #[command(about = "Clear a saved theme to inherit settings again")]
    Clear(WriteArgs),
    #[command(about = "Update one dotted path using the current saved version")]
    #[command(group(required_target()))]
    Set {
        #[arg(help = "Field to change, e.g. colors.light.accent or typography.mono")]
        path: String,
        #[arg(help = "A JSON value or plain text. Quote hex colors in your shell.")]
        value: String,
        #[command(flatten)]
        target: TargetArgs,
    },
}

#[derive(Args)]
pub struct TargetArgs {
    #[arg(long, help = "Select a Scope remote in this checkout")]
    remote: Option<String>,
    #[arg(long, conflicts_with_all = ["repository", "personal"], help = "Use your account theme across Scope")]
    account: bool,
    #[arg(
        long,
        conflicts_with = "personal",
        help = "Use the shared repository theme"
    )]
    repository: bool,
    #[arg(long, help = "Use your own override in this repository")]
    personal: bool,
}

fn required_target() -> clap::ArgGroup {
    clap::ArgGroup::new("theme_target")
        .required(true)
        .args(["personal", "repository", "account"])
}

#[derive(Args)]
#[command(group(required_target()))]
pub struct WriteArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(long, help = "Version reported by show or preview for the same target")]
    expected_version: u64,
}

impl TargetArgs {
    fn account(&self) -> bool {
        !self.repository && !self.personal
    }

    fn validate(&self, source: &str) -> anyhow::Result<()> {
        if self.account() {
            validate_account_theme(source)
        } else {
            validate_theme(source)
        }
        .map_err(|error| CliError::usage(terminal_text(&error)).into())
    }

    fn load(&self, file: &Path) -> anyhow::Result<String> {
        let source = read_text(file, MAX_THEME_BYTES)?;
        self.validate(&source)?;
        Ok(source)
    }

    fn connect(&self) -> anyhow::Result<ThemeClient> {
        let api_url = api::api_url()?;
        let (remote, target, flag) = if self.account() {
            if self.remote.is_some() {
                return Err(CliError::usage("--remote requires --repository or --personal").into());
            }
            (None, "account", "--account")
        } else {
            let checkout = discover_optional()?
                .map(|repo| GitSnapshot::read(&repo))
                .transpose()?;
            let remote = resolve_repository(checkout.as_ref(), &api_url, self.remote.as_deref())?;
            if self.repository {
                (Some(remote), "repository", "--repository")
            } else {
                (Some(remote), "personal", "--personal")
            }
        };
        let session = session_from_cache_or_browser(&api::http_client(&api_url)?, &api_url)?;
        Ok(ThemeClient {
            session,
            remote,
            target,
            flag,
        })
    }
}

struct ThemeClient {
    session: AuthenticatedSession,
    remote: Option<ScopeRemote>,
    target: &'static str,
    flag: &'static str,
}

impl ThemeClient {
    fn path(&self) -> String {
        match &self.remote {
            Some(remote) => routes::repo_theme(&remote.owner, &remote.repo, self.target),
            None => routes::ACCOUNT_THEME.to_owned(),
        }
    }

    fn get(&self) -> anyhow::Result<ThemeResponse> {
        api::get_theme(self.session.api(), &self.path())
    }

    fn resolve(&self, current: &ThemeResponse) -> anyhow::Result<Result<Value, String>> {
        let api = self.session.api();
        let result = if let Some(remote) = &self.remote {
            let account = api::get_theme(api, routes::ACCOUNT_THEME)?;
            let other = if self.target == "repository" {
                "personal"
            } else {
                "repository"
            };
            let other =
                api::get_theme(api, &routes::repo_theme(&remote.owner, &remote.repo, other))?;
            let (shared, personal) = if self.target == "repository" {
                (current, &other)
            } else {
                (&other, current)
            };
            resolve_theme(
                account.theme.as_deref(),
                shared.theme.as_deref(),
                personal.theme.as_deref(),
            )
        } else {
            resolve_theme(current.theme.as_deref(), None, None)
        };
        Ok(result)
    }

    fn emit(
        &self,
        name: &'static str,
        response: Value,
        version: u64,
        display: String,
    ) -> anyhow::Result<()> {
        let repo = self
            .remote
            .as_ref()
            .map(|r| format!("{}/{}", r.owner, r.repo));
        let mut guard = format!("{} --expected-version {version}", self.flag);
        if let Some(repo) = &repo {
            guard.push_str(&format!(" --repo {}", terminal_text(repo)));
        }
        let output = vec![guard, display];
        execution::emit(
            name,
            &json!({"target": self.target, "repo": repo, "response": response}),
            output,
        )
    }

    fn publish(
        &self,
        name: &'static str,
        expected_version: u64,
        theme: Option<String>,
    ) -> anyhow::Result<()> {
        let response = api::publish_theme(
            self.session.api(),
            &self.path(),
            &PublishTheme {
                expected_version,
                theme,
            },
        )?;
        let status = if response.theme.is_some() {
            "Published"
        } else {
            "Cleared"
        };
        self.emit(
            name,
            json!(response),
            response.version,
            format!("{status} theme"),
        )
    }

    fn preview(&self, file: &Path, bytes: usize) -> anyhow::Result<()> {
        let api_url = self.session.api().base_url;
        let url = match &self.remote {
            Some(remote) => preview_url(
                api_url,
                &[&remote.owner, &remote.repo, "settings"],
                &format!("section=appearance&themePreview={}", self.target),
            )?,
            None => preview_url(api_url, &["settings"], "themePreview=account")?,
        };
        let version = self.get()?.version;
        let file = terminal_text(&file.display().to_string());
        self.emit(
            "theme.preview",
            json!({"url": url, "version": version, "bytes": bytes}),
            version,
            format!("Open {url} and select {file} to preview locally."),
        )
    }
}

fn edit(source: Option<&str>, path: &str, value: String) -> anyhow::Result<String> {
    let mut theme: Value = serde_json::from_str(source.unwrap_or("{}"))?;
    let mut field = &mut theme;
    for (depth, key) in path.split('.').enumerate() {
        if key.is_empty() || depth >= 5 {
            return Err(CliError::usage("Invalid theme path. See scope theme schema").into());
        }
        field = field
            .as_object_mut()
            .ok_or_else(|| CliError::usage("Expected an object along the theme path"))?
            .entry(key)
            .or_insert_with(|| json!({}));
    }
    *field = serde_json::from_str(&value).unwrap_or(Value::String(value));
    Ok(serde_json::to_string(&theme)?)
}

fn list() -> anyhow::Result<()> {
    let schema: Value = serde_json::from_str(THEME_SCHEMA)?;
    let names = |key: &str| -> anyhow::Result<Vec<&str>> {
        let items = schema[key]
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("Missing {key}"))?;
        Ok(items.keys().map(String::as_str).collect())
    };
    let presets = names("presets")?;
    let palettes = names("palettes")?;
    let options: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_value(schema["options"].clone())?;
    let mut lines = vec![
        format!("extends  {}", presets.join(", ")),
        format!("palette  {}", palettes.join(", ")),
    ];
    for (name, choices) in &options {
        let prefix = if matches!(name.as_str(), "heading" | "body" | "mono") {
            "typography."
        } else {
            ""
        };
        lines.push(format!("{prefix}{name}  {}", choices.join(", ")));
    }
    lines.push("See scope theme schema for color, geometry, and surface overrides.".into());
    execution::emit(
        "theme.list",
        &json!({"presets": presets, "palettes": palettes, "options": options}),
        lines,
    )
}

pub fn run(command: Command) -> anyhow::Result<()> {
    match command {
        Command::Schema => execution::emit(
            "theme.schema",
            &serde_json::from_str::<Value>(THEME_SCHEMA)?,
            vec![THEME_SCHEMA.to_owned()],
        ),
        Command::List => list(),
        Command::Validate { file, target } => {
            let bytes = target.load(&file)?.len();
            execution::emit(
                "theme.validate",
                &json!({"valid": true, "bytes": bytes}),
                vec![format!("Valid theme ({bytes} bytes)")],
            )
        }
        Command::Show { target, resolved } => {
            let client = target.connect()?;
            let response = client.get()?;
            let mut result = json!(response);
            let display = if resolved {
                match client.resolve(&response)? {
                    Ok(values) => {
                        result["resolved"] = values;
                        serde_json::to_string_pretty(&result["resolved"])?
                    }
                    Err(reason) => {
                        result["resolution_error"] = json!(reason);
                        format!(
                            "{}\nScope uses its default colors for the affected mode.",
                            terminal_text(&reason)
                        )
                    }
                }
            } else if let Some(source) = &response.theme {
                serde_json::to_string_pretty(&serde_json::from_str::<Value>(source)?)?
            } else {
                "No theme saved".into()
            };
            client.emit("theme.show", result, response.version, display)
        }
        Command::Export(target) => {
            let response = target.connect()?.get()?;
            std::io::stdout()
                .lock()
                .write_all(response.theme.as_deref().unwrap_or("{}\n").as_bytes())?;
            Ok(())
        }
        Command::Preview { file, target } => {
            let bytes = target.load(&file)?.len();
            target.connect()?.preview(&file, bytes)
        }
        Command::Publish { file, write } => {
            let target = write.target;
            let source = target.load(&file)?;
            target
                .connect()?
                .publish("theme.publish", write.expected_version, Some(source))
        }
        Command::Clear(write) => {
            write
                .target
                .connect()?
                .publish("theme.clear", write.expected_version, None)
        }
        Command::Set {
            path,
            value,
            target,
        } => {
            let client = target.connect()?;
            let current = client.get()?;
            let source = edit(current.theme.as_deref(), &path, value)?;
            target.validate(&source)?;
            client.publish("theme.set", current.version, Some(source))
        }
    }
}

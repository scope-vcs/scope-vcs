use crate::{
    display::terminal_text,
    error::CliError,
    execution,
    git_repo::{GitRepo, discover_git_repo},
    repo_config::{load_worktree_scope_repo_config, repo_config_path},
    review::{
        git_paths::worktree_review_tree,
        policy::{rule_label, tree_visibilities},
        run_standalone_review,
        tree::{ReviewNodeKind, ReviewTree},
    },
};
use anyhow::Result;
use clap::{Parser, Subcommand};
use scope_domain::{
    policy::ScopePath,
    repo_config::{RepoConfig, repo_config_fingerprint},
    repo_visibility::{ReviewLabel, visibility_label},
    views::ZoneId,
};
use serde::Serialize;
use std::{fs, path::PathBuf};

mod log;
mod request;

#[derive(Debug, Parser)]
pub struct VisibilityArgs {
    #[arg(long, global = true, help = "Select a Scope remote in this checkout")]
    pub remote: Option<String>,
    #[command(subcommand)]
    pub command: VisibilityCommand,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum PolicyMode {
    Direct,
    Independent,
}

#[derive(Debug, Parser)]
pub struct Decision {
    #[arg(value_name = "VIS_ID")]
    pub id: String,
    #[arg(
        long,
        help = "Confirm this exact request after reviewing it with the user"
    )]
    pub yes: bool,
}

#[derive(Debug, Subcommand)]
pub enum VisibilityCommand {
    #[command(about = "Edit local visibility rules in an interactive terminal")]
    Edit,
    #[command(about = "Show local file access or inspect a visibility request by ID")]
    Show { id: Option<String> },
    #[command(about = "Explain the effective rule for a repository-relative path")]
    Explain { path: String },
    #[command(about = "Validate the local configuration without saving or publishing it")]
    Validate,
    #[command(about = "Preview the current draft against Scope, or compare offline with --config")]
    Preview {
        #[arg(
            long,
            value_name = "FILE",
            help = "Proposed repo config JSON file, compared against the current local config"
        )]
        config: Option<PathBuf>,
    },
    #[command(about = "Propose local file rules for review without changing live access")]
    Request {
        #[arg(long, help = "Explain why file access should change")]
        reason: String,
    },
    #[command(about = "Review and apply a local draft when allowed by repository policy")]
    Publish {
        #[arg(long, default_value = "Publish local visibility rules")]
        reason: String,
        #[arg(
            long,
            requires = "expected_preview",
            help = "Confirm only after the user approves this preview"
        )]
        yes: bool,
        #[arg(
            long,
            requires = "yes",
            help = "Preview ID from scope visibility preview"
        )]
        expected_preview: Option<String>,
    },
    #[command(flatten)]
    Review(ReviewCommand),
    #[command(about = "List visibility changes on Scope, newest first; requires scope login")]
    Log {
        #[arg(long, help = "Continue from the cursor printed by a previous page")]
        before: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ReviewCommand {
    #[command(about = "List visibility requests, newest first")]
    List {
        #[arg(long)]
        before: Option<String>,
    },
    #[command(about = "Review and approve a pending visibility request")]
    Approve(Decision),
    #[command(about = "Review and decline a pending visibility request")]
    Decline(Decision),
    #[command(
        about = "Show the review policy or set it as owner. Independent requires a different approver"
    )]
    Policy {
        mode: Option<PolicyMode>,
        #[arg(long, requires = "mode")]
        yes: bool,
    },
}

#[derive(Serialize)]
struct PathVisibility {
    path: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    zone: Option<ZoneId>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    mixed: bool,
    rule: String,
    managed: bool,
}

#[derive(Serialize)]
struct VisibilityReport {
    source: &'static str,
    config_path: PathBuf,
    config_hash: String,
    config: RepoConfig,
    paths: Vec<PathVisibility>,
}

#[derive(Serialize)]
struct VisibilityChange {
    path: String,
    before_zone: ZoneId,
    after_zone: ZoneId,
    rule: String,
}

#[derive(Serialize)]
struct PreviewReport {
    comparison: &'static str,
    candidate_path: PathBuf,
    base_config_hash: String,
    candidate_config_hash: String,
    config_changed: bool,
    changes: Vec<VisibilityChange>,
    candidate_config: RepoConfig,
}

pub fn run(args: VisibilityArgs) -> Result<()> {
    match args.command {
        VisibilityCommand::Edit => {
            if execution::json() || !execution::interactive() {
                return Err(CliError::usage(
                    "scope visibility edit requires an interactive terminal; use scope visibility show, explain, validate, or preview for noninteractive inspection",
                ).into());
            }
            run_standalone_review(&discover_git_repo("scope visibility edit")?)
        }
        VisibilityCommand::Show { id: None } => {
            let repo = discover_git_repo("scope visibility")?;
            show(&repo, load_config(&repo)?)
        }
        VisibilityCommand::Explain { path } => {
            let repo = discover_git_repo("scope visibility")?;
            explain(&repo, &load_config(&repo)?, &path)
        }
        VisibilityCommand::Validate => {
            let repo = discover_git_repo("scope visibility")?;
            let config = load_config(&repo)?;
            execution::emit(
                "visibility.validate",
                &serde_json::json!({
                    "valid": true,
                    "source": "local worktree configuration",
                    "config_path": repo_config_path(&repo.root)?,
                    "config_hash": repo_config_fingerprint(&config)?,
                }),
                vec!["Local visibility configuration is valid.".to_string()],
            )
        }
        VisibilityCommand::Preview {
            config: Some(candidate),
        } => {
            let repo = discover_git_repo("scope visibility")?;
            preview(&repo, &load_config(&repo)?, candidate)
        }
        VisibilityCommand::Log { before } => log::run(args.remote.as_deref(), before.as_deref()),
        VisibilityCommand::Preview { config: None } => request::draft(
            args.remote.as_deref(),
            "Preview file visibility".into(),
            request::Draft::Preview,
        ),
        VisibilityCommand::Request { reason } => {
            request::draft(args.remote.as_deref(), reason, request::Draft::Request)
        }
        VisibilityCommand::Publish {
            reason,
            expected_preview,
            ..
        } => request::draft(
            args.remote.as_deref(),
            reason,
            request::Draft::Publish(expected_preview),
        ),
        VisibilityCommand::Review(command) => request::run(args.remote.as_deref(), command),
        VisibilityCommand::Show { id: Some(id) } => request::inspect(args.remote.as_deref(), id),
    }
}

fn load_config(repo: &GitRepo) -> Result<RepoConfig> {
    load_worktree_scope_repo_config(&repo.root).map_err(|error| {
        CliError::usage(format!(
            "Cannot inspect local visibility configuration: {error:#}. Initialize it with scope init or scope clone, or edit it with scope visibility edit."
        ))
        .into()
    })
}

fn show(repo: &GitRepo, config: RepoConfig) -> Result<()> {
    let tree = worktree_review_tree(repo)?;
    let paths = path_visibilities(&config, &tree)
        .into_iter()
        .filter(|path| path.kind == "file")
        .collect::<Vec<_>>();
    let mut lines = vec![format!(
        "Local worktree configuration, default {}. Paths include tracked and untracked files; ignored files are excluded.",
        zone_name(&config.files.default)
    )];
    for rule in &config.files.rules {
        lines.push(format!(
            "Rule {}: {}",
            escaped(&rule.path),
            zone_name(&rule.zone)
        ));
    }
    lines.extend(paths.iter().map(path_line));
    execution::emit(
        "visibility.show",
        &VisibilityReport {
            source: "local worktree configuration",
            config_path: repo_config_path(&repo.root)?,
            config_hash: repo_config_fingerprint(&config)?,
            config,
            paths,
        },
        lines,
    )
}

fn explain(repo: &GitRepo, config: &RepoConfig, input: &str) -> Result<()> {
    let relative = input.strip_prefix("./").unwrap_or(input);
    let path = if relative == "." {
        "/".to_string()
    } else if relative.starts_with('/') {
        relative.to_string()
    } else {
        format!("/{relative}")
    };
    let normalized = ScopePath::parse(&path)
        .map_err(|error| CliError::usage(format!("Invalid repository path: {error}")))?;
    let tree = worktree_review_tree(repo)?;
    let known = tree
        .nodes()
        .iter()
        .any(|node| node.path == normalized.as_str());
    let tree = if known {
        tree
    } else {
        ReviewTree::from_paths(
            &[normalized.as_str().trim_start_matches('/').to_string()],
            &[],
        )
    };
    let report = path_visibilities(config, &tree)
        .into_iter()
        .find(|entry| entry.path == normalized.as_str())
        .ok_or_else(|| CliError::usage("Cannot inspect this repository path"))?;
    execution::emit(
        "visibility.explain",
        &serde_json::json!({
            "source": "local worktree configuration",
            "present_in_worktree": known,
            "path": report,
        }),
        vec![path_line(&report)],
    )
}

fn preview(repo: &GitRepo, config: &RepoConfig, candidate_path: PathBuf) -> Result<()> {
    let bytes = fs::read(&candidate_path)
        .map_err(|error| CliError::usage(format!("Cannot read proposed configuration: {error}")))?;
    let candidate = RepoConfig::parse_json(&bytes)
        .map_err(|error| CliError::usage(format!("Invalid proposed configuration: {error}")))?;
    let tree = worktree_review_tree(repo)?;
    let before = path_visibilities(config, &tree);
    let after = path_visibilities(&candidate, &tree);
    #[expect(clippy::expect_used)]
    let changes = before
        .into_iter()
        .zip(after)
        .filter(|(before, after)| before.kind == "file" && before.zone != after.zone)
        .map(|(before, after)| VisibilityChange {
            path: after.path,
            before_zone: before
                .zone
                .expect("file visibility is always a single zone"),
            after_zone: after.zone.expect("file visibility is always a single zone"),
            rule: after.rule,
        })
        .collect::<Vec<_>>();
    let mut lines = vec![
        "Offline preview against local configuration, using tracked and untracked worktree files. Ignored files are excluded. Server configuration and committed push contents are not compared.".to_string(),
        format!("{} file visibility changes. Nothing was saved or published.", changes.len()),
    ];
    lines.extend(changes.iter().map(|change| {
        format!(
            "{}: {} -> {} ({})",
            escaped(&change.path),
            zone_name(&change.before_zone),
            zone_name(&change.after_zone),
            escaped(&change.rule)
        )
    }));
    execution::emit(
        "visibility.preview",
        &PreviewReport {
            comparison: "offline: proposed file against local worktree configuration",
            candidate_path,
            base_config_hash: repo_config_fingerprint(config)?,
            candidate_config_hash: repo_config_fingerprint(&candidate)?,
            config_changed: config != &candidate,
            changes,
            candidate_config: candidate,
        },
        lines,
    )
}

fn path_visibilities(config: &RepoConfig, tree: &ReviewTree) -> Vec<PathVisibility> {
    let visibilities = tree_visibilities(config, tree);
    tree.nodes()
        .iter()
        .map(|node| PathVisibility {
            path: node.path.clone(),
            kind: match node.kind {
                ReviewNodeKind::Root => "root",
                ReviewNodeKind::Directory => "directory",
                ReviewNodeKind::File => "file",
            },
            zone: match &visibilities[node.id] {
                ReviewLabel::Zone(zone) => Some(zone.clone()),
                ReviewLabel::Mixed => None,
            },
            mixed: visibilities[node.id] == ReviewLabel::Mixed,
            rule: rule_label(config, node),
            managed: node.reserved,
        })
        .collect()
}

fn path_line(path: &PathVisibility) -> String {
    format!(
        "{} {} ({})",
        path.zone
            .as_ref()
            .map(zone_name)
            .unwrap_or_else(|| "mixed".into()),
        escaped(&path.path),
        escaped(&path.rule)
    )
}

fn zone_name(zone: &ZoneId) -> String {
    terminal_text(&visibility_label(ReviewLabel::Zone(zone.clone())))
}

fn escaped(value: &str) -> String {
    value.escape_debug().to_string()
}

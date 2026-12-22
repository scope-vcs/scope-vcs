use crate::{
    display::terminal_text,
    error::CliError,
    execution,
    git_repo::discover_git_repo,
    repo_config::{
        load_worktree_scope_repo_config, repo_config_path, write_worktree_scope_repo_config,
    },
};
use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use scope_domain::{
    repo_config::{RepoConfig, RepoConfigError},
    views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId},
};
use serde_json::json;
use std::collections::BTreeSet;
use unicode_width::UnicodeWidthStr;

const PUBLISH_HINT: &str =
    "View and zone definitions are local only. Visibility requests support file rules.";

#[derive(Debug, Parser)]
pub struct ViewArgs {
    #[command(subcommand)]
    pub command: ViewCommand,
}

#[derive(Debug, Subcommand)]
pub enum ViewCommand {
    #[command(about = "List the zones and views in the local repository configuration")]
    List,
    #[command(flatten)]
    Edit(ViewEdit),
}

#[derive(Clone, Debug, Subcommand)]
pub enum ViewEdit {
    #[command(about = "Add a view to the local repository configuration")]
    Add {
        #[arg(value_parser = parse_view_id)]
        id: ViewId,
        #[arg(long, help = "Display name shown wherever the view appears")]
        name: String,
        #[arg(
            long = "zone",
            value_name = "ZONE",
            value_parser = parse_zone_id,
            help = "Zone whose files this view shows; repeat for several"
        )]
        zones: Vec<ZoneId>,
        #[arg(
            long,
            help = "Let anyone, including signed-out readers, read this view"
        )]
        anyone: bool,
    },
    #[command(about = "Rename a view; its id stays the same")]
    Rename {
        #[arg(value_parser = parse_view_id)]
        id: ViewId,
        name: String,
    },
    #[command(about = "Remove a view")]
    Remove {
        #[arg(value_parser = parse_view_id)]
        id: ViewId,
    },
    #[command(about = "Add or remove a zone that this view shows")]
    Zones {
        #[arg(value_parser = parse_view_id)]
        id: ViewId,
        #[command(flatten)]
        change: ZoneChange,
    },
    #[command(about = "Add a zone that files can be labelled with")]
    AddZone {
        #[arg(value_parser = parse_zone_id)]
        zone: ZoneId,
    },
    #[command(about = "Remove a zone that no file, rule, or view uses")]
    RemoveZone {
        #[arg(value_parser = parse_zone_id)]
        zone: ZoneId,
    },
}

#[derive(Args, Clone, Debug)]
#[group(required = true, multiple = false)]
pub struct ZoneChange {
    #[arg(long, value_name = "ZONE", value_parser = parse_zone_id)]
    pub add: Option<ZoneId>,
    #[arg(long, value_name = "ZONE", value_parser = parse_zone_id)]
    pub remove: Option<ZoneId>,
}

pub fn parse_view_id(value: &str) -> Result<ViewId, String> {
    ViewId::parse(value).map_err(|error| error.message)
}

pub(crate) fn parse_zone_id(value: &str) -> Result<ZoneId, String> {
    ZoneId::parse(value).map_err(|error| error.message)
}

pub fn run(args: ViewArgs) -> Result<()> {
    let repo = discover_git_repo("scope view")?;
    let config = load_worktree_scope_repo_config(&repo.root).map_err(|error| {
        CliError::usage(format!(
            "Cannot read local repository configuration: {error:#}. Initialize it with scope init, scope clone, or scope pull."
        ))
    })?;
    let config_path = repo_config_path(&repo.root)?;
    match args.command {
        ViewCommand::List => execution::emit(
            "view.list",
            &json!({"config_path": config_path, "zones": config.views().zones(), "views": view_definitions(config.views())}),
            view_table(config.views()),
        ),
        ViewCommand::Edit(edit) => {
            let edited = apply_view_command(config.clone(), &edit)?;
            let changed = edited != config;
            if changed {
                write_worktree_scope_repo_config(&repo.root, &edited)?;
            }
            execution::emit(
                "view.edit",
                &json!({"config_path": config_path, "changed": changed, "zones": edited.views().zones(), "views": view_definitions(edited.views())}),
                vec![edit_summary(&edit, changed, edited.views())],
            )
        }
    }
}

fn view_definitions(views: &Views) -> Vec<&ViewDefinition> {
    views.iter().collect()
}

pub(crate) fn apply_view_command(mut config: RepoConfig, edit: &ViewEdit) -> Result<RepoConfig> {
    let mut zones = config.views().zones().to_vec();
    let mut definitions = config.views().iter().cloned().collect::<Vec<_>>();
    match edit {
        ViewEdit::Add {
            id,
            name,
            zones,
            anyone,
        } => definitions.push(ViewDefinition {
            id: id.clone(),
            name: name.trim().to_string(),
            zones: ViewZones::Some(zones.iter().cloned().collect()),
            readers: if *anyone {
                ViewReaders::Anyone
            } else {
                ViewReaders::Assigned
            },
        }),
        ViewEdit::Rename { id, name } => {
            definition_mut(&mut definitions, id)?.name = name.trim().to_string();
        }
        ViewEdit::Remove { id } => {
            definition_mut(&mut definitions, id)?;
            definitions.retain(|definition| &definition.id != id);
        }
        ViewEdit::Zones { id, change } => {
            let definition = definition_mut(&mut definitions, id)?;
            let ViewZones::Some(shown) = &mut definition.zones else {
                return Err(CliError::usage(format!("view {id} already shows every zone")).into());
            };
            edit_zones(id, shown, change)?;
        }
        ViewEdit::AddZone { zone } => {
            if zones.contains(zone) {
                return Err(CliError::usage(format!("zone {zone} already exists")).into());
            }
            zones.push(zone.clone());
        }
        ViewEdit::RemoveZone { zone } => {
            if !zones.contains(zone) {
                return Err(CliError::usage(format!("Unknown zone {zone}")).into());
            }
            zones.retain(|known| known != zone);
        }
    }
    config.views = Views::new(zones, definitions)
        .map_err(|error| CliError::usage(format!("Cannot {}: {}", action(edit), error.message)))?;
    config.validate().map_err(|error| match error {
        RepoConfigError::UnknownZone(zone) => CliError::usage(format!(
            "Cannot {}: the file default or a file rule still labels paths with {zone}; relabel them with scope visibility edit first",
            action(edit)
        )),
        other @ (RepoConfigError::InvalidJson(_)
        | RepoConfigError::InvalidKind
        | RepoConfigError::InvalidVersion
        | RepoConfigError::RelativePath
        | RepoConfigError::InvalidSegment
        | RepoConfigError::ReservedControlPath(_)) => {
            CliError::usage(format!("Cannot {}: {other}", action(edit)))
        }
    })?;
    Ok(config)
}

fn definition_mut<'a>(
    definitions: &'a mut [ViewDefinition],
    id: &ViewId,
) -> Result<&'a mut ViewDefinition> {
    definitions
        .iter_mut()
        .find(|definition| &definition.id == id)
        .ok_or_else(|| CliError::usage(format!("Unknown view {id}")).into())
}

fn edit_zones(id: &ViewId, shown: &mut BTreeSet<ZoneId>, change: &ZoneChange) -> Result<()> {
    if let Some(added) = &change.add {
        shown.insert(added.clone());
    }
    if let Some(removed) = &change.remove
        && !shown.remove(removed)
    {
        return Err(CliError::usage(format!("view {id} does not show zone {removed}")).into());
    }
    Ok(())
}

fn action(edit: &ViewEdit) -> String {
    match edit {
        ViewEdit::Add { id, .. } => format!("add view {id}"),
        ViewEdit::Rename { id, .. } => format!("rename view {id}"),
        ViewEdit::Remove { id } => format!("remove view {id}"),
        ViewEdit::Zones { id, .. } => format!("change the zones view {id} shows"),
        ViewEdit::AddZone { zone } => format!("add zone {zone}"),
        ViewEdit::RemoveZone { zone } => format!("remove zone {zone}"),
    }
}

fn edit_summary(edit: &ViewEdit, changed: bool, views: &Views) -> String {
    if !changed {
        return "Local repository configuration is unchanged.".to_string();
    }
    let name = |id: &ViewId| terminal_text(views.display_name(id));
    let summary = match edit {
        ViewEdit::Add { id, .. } => format!("Added view {id} ({}).", name(id)),
        ViewEdit::Rename { id, .. } => format!("Renamed view {id} to {}.", name(id)),
        ViewEdit::Remove { id } => format!("Removed view {id}."),
        ViewEdit::Zones { id, change } => match (&change.add, &change.remove) {
            (Some(added), _) => format!("View {} now shows zone {added}.", name(id)),
            (_, Some(removed)) => format!("View {} no longer shows zone {removed}.", name(id)),
            (None, None) => unreachable!("clap requires --add or --remove"),
        },
        ViewEdit::AddZone { zone } => format!("Added zone {zone}."),
        ViewEdit::RemoveZone { zone } => format!("Removed zone {zone}."),
    };
    format!("{summary} {PUBLISH_HINT}")
}

fn view_table(views: &Views) -> Vec<String> {
    let rows = std::iter::once(["ID", "NAME", "ZONES", "READERS"].map(String::from))
        .chain(views.iter().map(|definition| {
            [
                definition.id.to_string(),
                terminal_text(&definition.name),
                zones_label(&definition.zones),
                match definition.readers {
                    ViewReaders::Anyone => "anyone",
                    ViewReaders::Assigned => "assigned members",
                }
                .to_string(),
            ]
        }))
        .collect::<Vec<_>>();
    let widths = (0..3)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].width())
                .max()
                .unwrap_or(0)
        })
        .collect::<Vec<_>>();
    rows.iter()
        .map(|row| {
            let mut line = String::new();
            for (column, width) in widths.iter().enumerate() {
                line.push_str(&row[column]);
                line.push_str(&" ".repeat(width - row[column].width() + 2));
            }
            line.push_str(&row[3]);
            line
        })
        .collect()
}

fn zones_label(zones: &ViewZones) -> String {
    match zones {
        ViewZones::All => "every zone".to_string(),
        ViewZones::Some(shown) if shown.is_empty() => "-".to_string(),
        ViewZones::Some(shown) => shown
            .iter()
            .map(ZoneId::as_str)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;

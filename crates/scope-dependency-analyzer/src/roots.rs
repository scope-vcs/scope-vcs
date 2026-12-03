use crate::{
    findings::repository_gap,
    snapshot::{self, Inventory},
};
use scope_domain::{
    dependency_analysis::DependencyGap,
    dependency_graph::{
        DependencyRoot, DependencyRootKind, configured_roots, convention_roots,
        is_workflow_root_file, sorted_roots,
    },
    repo_config::RepoConfig,
};
use serde_json::Value;
use std::{fs, path::Path};

const MAX_ROOT_SOURCE_BYTES: u64 = 1024 * 1024;
const PACKAGE_MANIFEST: &str = "package.json";
const PACKAGE_ENTRY_FIELDS: &[&str] = &["main", "module", "browser"];
const SCRIPT_EXTENSIONS: &[&str] = &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"];
const RESOLVE_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
const TOKEN_SEPARATORS: &[char] = &[
    ';', '&', '|', '(', ')', '"', '\'', '`', '=', ',', '[', ']', '{', '}', '<', '>',
];
const WORKING_DIRECTORY_KEY: &str = "working-directory:";

#[derive(Debug, Default)]
pub struct RootDiscovery {
    pub roots: Vec<DependencyRoot>,
    pub gaps: Vec<DependencyGap>,
}

pub fn discover_js_ts_roots(
    snapshot_root: &Path,
    manifest: Option<&Path>,
    config: Option<&RepoConfig>,
) -> RootDiscovery {
    match snapshot::inventory(snapshot_root, manifest) {
        Ok(inventory) => inventory_roots(&inventory, config),
        Err(error) => RootDiscovery {
            roots: Vec::new(),
            gaps: vec![repository_gap(format!(
                "entry roots could not be discovered: {}",
                error.0
            ))],
        },
    }
}

pub(crate) fn inventory_roots(inventory: &Inventory, config: Option<&RepoConfig>) -> RootDiscovery {
    let mut paths = inventory.all_files.iter().cloned().collect::<Vec<_>>();
    paths.sort();
    let mut roots = convention_roots(&paths);
    if let Some(config) = config {
        roots.extend(configured_roots(&paths, config));
    }
    let mut gaps = Vec::new();
    for path in &paths {
        let discovered = if is_package_manifest(path) {
            package_roots(inventory, path, &mut gaps)
        } else if is_workflow_root_file(path) {
            workflow_roots(inventory, path)
        } else {
            continue;
        };
        match discovered {
            Ok(discovered) => roots.extend(discovered),
            Err(reason) => gaps.push(DependencyGap {
                path: path.clone(),
                reason,
            }),
        }
    }
    RootDiscovery {
        roots: sorted_roots(roots),
        gaps,
    }
}

fn is_package_manifest(path: &str) -> bool {
    path == PACKAGE_MANIFEST || path.ends_with("/package.json")
}

fn read_text(inventory: &Inventory, path: &str) -> Result<String, String> {
    let absolute = inventory.materialized_path(path).map_err(|error| error.0)?;
    let metadata = fs::symlink_metadata(&absolute)
        .map_err(|error| format!("entry root source could not be inspected: {error}"))?;
    if !metadata.is_file() {
        return Err("entry root source is not a regular file".into());
    }
    if metadata.len() > MAX_ROOT_SOURCE_BYTES {
        return Err(format!(
            "entry root source exceeds {MAX_ROOT_SOURCE_BYTES} bytes"
        ));
    }
    fs::read_to_string(absolute)
        .map_err(|error| format!("entry root source could not be read: {error}"))
}

fn package_roots(
    inventory: &Inventory,
    manifest_path: &str,
    gaps: &mut Vec<DependencyGap>,
) -> Result<Vec<DependencyRoot>, String> {
    let manifest = serde_json::from_str::<Value>(&read_text(inventory, manifest_path)?)
        .map_err(|error| format!("package manifest is not valid JSON: {error}"))?;
    let directory = manifest_path
        .strip_suffix(PACKAGE_MANIFEST)
        .unwrap_or_default();
    let mut roots = Vec::new();
    let mut add = |specifier: &str, kind: DependencyRootKind, field: String| {
        if let Some(path) = resolve(inventory, directory, specifier) {
            roots.push(DependencyRoot::new(
                path,
                kind,
                format!("{manifest_path}#{field}"),
            ));
        }
    };
    for field in PACKAGE_ENTRY_FIELDS {
        if let Some(specifier) = manifest.get(field).and_then(Value::as_str) {
            add(specifier, DependencyRootKind::PackageEntry, (*field).into());
        }
    }
    match manifest.get("bin") {
        Some(Value::String(specifier)) => {
            add(specifier, DependencyRootKind::PackageEntry, "bin".into());
        }
        Some(Value::Object(entries)) => {
            for (name, specifier) in entries {
                if let Some(specifier) = specifier.as_str() {
                    add(
                        specifier,
                        DependencyRootKind::PackageEntry,
                        format!("bin.{name}"),
                    );
                }
            }
        }
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_)) | None => {}
    }
    let mut exports = Vec::new();
    if let Some(value) = manifest.get("exports") {
        collect_strings(value, &mut exports);
    }
    let mut pattern_roots = Vec::new();
    for specifier in exports {
        match specifier.matches('*').count() {
            0 => add(
                specifier,
                DependencyRootKind::PackageEntry,
                "exports".into(),
            ),
            1 => pattern_roots.extend(
                export_pattern_matches(inventory, directory, specifier).into_iter().map(|path| {
                    DependencyRoot::new(
                        path,
                        DependencyRootKind::PackageEntry,
                        format!("{manifest_path}#exports"),
                    )
                }),
            ),
            _ => gaps.push(DependencyGap {
                path: manifest_path.to_string(),
                reason: format!(
                    "package export pattern {specifier:?} has more than one wildcard and was not expanded"
                ),
            }),
        }
    }
    if let Some(Value::Object(scripts)) = manifest.get("scripts") {
        for (name, command) in scripts {
            for token in command.as_str().map(script_tokens).unwrap_or_default() {
                add(token, DependencyRootKind::Script, format!("scripts.{name}"));
            }
        }
    }
    roots.extend(pattern_roots);
    Ok(roots)
}

fn workflow_roots(
    inventory: &Inventory,
    workflow_path: &str,
) -> Result<Vec<DependencyRoot>, String> {
    let text = read_text(inventory, workflow_path)?;
    let mut directories = vec![String::new()];
    for line in text.lines() {
        if let Some((_, value)) = line.split_once(WORKING_DIRECTORY_KEY) {
            let value = value.trim().trim_matches(['"', '\'']).trim_end_matches('/');
            let value = value.strip_prefix("./").unwrap_or(value);
            if !value.is_empty() && value != "." {
                directories.push(format!("{value}/"));
            }
        }
    }
    directories.sort();
    directories.dedup();
    let mut roots = Vec::new();
    for token in script_tokens(&text) {
        for directory in &directories {
            if let Some(path) = resolve(inventory, directory, token) {
                roots.push(DependencyRoot::new(
                    path,
                    DependencyRootKind::Workflow,
                    workflow_path,
                ));
            }
        }
    }
    Ok(roots)
}

fn collect_strings<'a>(value: &'a Value, strings: &mut Vec<&'a str>) {
    match value {
        Value::String(string) => strings.push(string),
        Value::Array(values) => values
            .iter()
            .for_each(|value| collect_strings(value, strings)),
        Value::Object(entries) => entries
            .values()
            .for_each(|value| collect_strings(value, strings)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn script_tokens(command: &str) -> Vec<&str> {
    command
        .split(|character: char| character.is_whitespace() || TOKEN_SEPARATORS.contains(&character))
        .filter(|token| {
            token
                .rsplit_once('.')
                .is_some_and(|(_, extension)| SCRIPT_EXTENSIONS.contains(&extension))
        })
        .collect()
}

fn resolve(inventory: &Inventory, directory: &str, specifier: &str) -> Option<String> {
    if specifier.is_empty()
        || specifier.starts_with('/')
        || specifier.contains(['*', '\\', '$'])
        || specifier.contains("://")
    {
        return None;
    }
    let joined = normalize(&format!("{directory}{specifier}"))?;
    let mut candidates = std::iter::once(joined.clone())
        .chain(
            RESOLVE_EXTENSIONS
                .iter()
                .map(|extension| format!("{joined}.{extension}")),
        )
        .chain(
            RESOLVE_EXTENSIONS
                .iter()
                .map(|extension| format!("{joined}/index.{extension}")),
        );
    candidates.find(|candidate| inventory.all_files.contains(candidate))
}

fn export_pattern_matches(inventory: &Inventory, directory: &str, specifier: &str) -> Vec<String> {
    if specifier.starts_with('/') || specifier.contains(['\\', '$']) || specifier.contains("://") {
        return Vec::new();
    }
    let Some(pattern) = normalize(&format!("{directory}{specifier}")) else {
        return Vec::new();
    };
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return Vec::new();
    };
    let mut matches = inventory
        .all_files
        .iter()
        .filter(|path| {
            path.len() > prefix.len() + suffix.len()
                && path.starts_with(prefix)
                && path.ends_with(suffix)
        })
        .cloned()
        .collect::<Vec<_>>();
    matches.sort();
    matches
}

fn normalize(path: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            segment => segments.push(segment),
        }
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

#[cfg(test)]
#[path = "roots_tests.rs"]
mod tests;

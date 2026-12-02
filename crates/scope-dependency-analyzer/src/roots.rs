use crate::snapshot::{self, Inventory};
use scope_domain::{
    dependency_graph::{
        DependencyRoot, DependencyRootKind, configured_roots, convention_roots, sorted_roots,
    },
    repo_config::RepoConfig,
};
use serde_json::Value;
use std::{fs, path::Path};

const MAX_ROOT_SOURCE_BYTES: u64 = 1024 * 1024;
const PACKAGE_MANIFEST: &str = "package.json";
const WORKFLOW_DIRECTORY: &str = ".github/workflows/";
const PACKAGE_ENTRY_FIELDS: &[&str] = &["main", "module", "browser"];
const SCRIPT_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "ts", "tsx"];
const RESOLVE_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
const TOKEN_SEPARATORS: &[char] = &[
    ';', '&', '|', '(', ')', '"', '\'', '`', '=', ',', '[', ']', '{', '}', '<', '>',
];
const WORKING_DIRECTORY_KEY: &str = "working-directory:";

pub fn discover_js_ts_roots(
    snapshot_root: &Path,
    manifest: Option<&Path>,
    config: Option<&RepoConfig>,
) -> Vec<DependencyRoot> {
    let Ok(inventory) = snapshot::inventory(snapshot_root, manifest) else {
        return Vec::new();
    };
    let mut paths = inventory.all_files.iter().cloned().collect::<Vec<_>>();
    paths.sort();
    let mut roots = convention_roots(&paths);
    if let Some(config) = config {
        roots.extend(configured_roots(&paths, config));
    }
    for path in &paths {
        if is_package_manifest(path) {
            roots.extend(package_roots(&inventory, path));
        } else if is_workflow(path) {
            roots.extend(workflow_roots(&inventory, path));
        }
    }
    sorted_roots(roots)
}

fn is_package_manifest(path: &str) -> bool {
    path == PACKAGE_MANIFEST || path.ends_with("/package.json")
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(WORKFLOW_DIRECTORY).is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

fn read_text(inventory: &Inventory, path: &str) -> Option<String> {
    let absolute = inventory.materialized_path(path).ok()?;
    let metadata = fs::symlink_metadata(&absolute).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ROOT_SOURCE_BYTES {
        return None;
    }
    fs::read_to_string(absolute).ok()
}

fn package_roots(inventory: &Inventory, manifest_path: &str) -> Vec<DependencyRoot> {
    let Some(manifest) = read_text(inventory, manifest_path)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return Vec::new();
    };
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
    for specifier in exports {
        add(
            specifier,
            DependencyRootKind::PackageEntry,
            "exports".into(),
        );
    }
    if let Some(Value::Object(scripts)) = manifest.get("scripts") {
        for (name, command) in scripts {
            for token in command.as_str().map(script_tokens).unwrap_or_default() {
                add(token, DependencyRootKind::Script, format!("scripts.{name}"));
            }
        }
    }
    roots
}

fn workflow_roots(inventory: &Inventory, workflow_path: &str) -> Vec<DependencyRoot> {
    let Some(text) = read_text(inventory, workflow_path) else {
        return Vec::new();
    };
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
    roots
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

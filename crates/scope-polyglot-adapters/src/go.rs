use crate::{
    go_source::{go_imports, go_package_name},
    paths::{depth, extension, file_name, is_within, join, parent_directory},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult, MAX_SOURCE_BYTES,
    },
};
use std::collections::BTreeSet;

const GO_MAIN_PACKAGE_ENTRY: &str = "go package main";

#[derive(Clone, Debug, PartialEq, Eq)]
struct GoModule {
    directory: String,
    path: String,
    replacements: Vec<(String, String)>,
}

enum GoTarget {
    Package(String),
    Missing,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoFileRole {
    Production,
    InternalTest,
    ExternalTest,
}

impl GoFileRole {
    fn of(path: &str, package: Option<&str>) -> Self {
        if !path.ends_with("_test.go") {
            Self::Production
        } else if package.is_some_and(|name| name.ends_with("_test")) {
            Self::ExternalTest
        } else {
            Self::InternalTest
        }
    }
}

struct GoIndex {
    modules: Vec<GoModule>,
    prefixes: Vec<(String, String)>,
    package_directories: BTreeSet<String>,
}

pub fn analyze_go(files: &[AdapterInputFile], tracked_paths: &BTreeSet<String>) -> AdapterResult {
    let mut result = AdapterResult::default();
    let mut modules = Vec::new();
    for file in files
        .iter()
        .filter(|file| file_name(&file.path) == "go.mod" && !is_ignored(&file.path))
    {
        let Some(content) = file.content.as_deref() else {
            result.gap(&file.path, "go.mod content is not materialized");
            continue;
        };
        match parse_go_mod(parent_directory(&file.path), content) {
            Ok(module) => modules.push(module),
            Err(reason) => result.gap(&file.path, reason),
        }
    }
    modules.sort_by(|left, right| {
        depth(&right.directory)
            .cmp(&depth(&left.directory))
            .then_with(|| left.directory.cmp(&right.directory))
    });
    let mut prefixes = modules
        .iter()
        .map(|module| (module.path.clone(), module.directory.clone()))
        .collect::<Vec<_>>();
    prefixes.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    let index = GoIndex {
        modules,
        prefixes,
        package_directories: tracked_paths
            .iter()
            .filter(|path| is_go_source(path))
            .map(|path| parent_directory(path).to_owned())
            .collect(),
    };
    for file in files.iter().filter(|file| is_go_source(&file.path)) {
        let Some(content) = result.source(file, AdapterLanguage::Go, MAX_SOURCE_BYTES) else {
            continue;
        };
        let role = GoFileRole::of(&file.path, go_package_name(content));
        if role == GoFileRole::Production && go_package_name(content) == Some("main") {
            result.entry(&file.path, GO_MAIN_PACKAGE_ENTRY);
        }
        let directory = parent_directory(&file.path);
        let member = (AdapterNodeKind::File, file.path.as_str());
        let package = index.package_key(directory);
        let owner = (AdapterNodeKind::Package, package.as_str());
        let memberships = match role {
            GoFileRole::Production => [Some((member, owner)), Some((owner, member))],
            GoFileRole::InternalTest => [Some((member, owner)), None],
            GoFileRole::ExternalTest => [None, None],
        };
        for (source, target) in memberships.into_iter().flatten() {
            result.node(AdapterNodeKind::Package, &package, AdapterLanguage::Go);
            result.edge(
                source,
                target,
                AdapterEdgeKind::PackageMember,
                AdapterEdgePrecision::Confirmed,
            );
        }
        let importer = index.owning_module(directory);
        for import in go_imports(content).into_iter().filter(|path| *path != "C") {
            let (kind, key) = match index.resolve(importer, import) {
                GoTarget::Package(target) => (AdapterNodeKind::Package, index.package_key(&target)),
                GoTarget::External => (AdapterNodeKind::External, import.to_owned()),
                GoTarget::Missing => {
                    result.gap(
                        &file.path,
                        format!("unresolved Go package import: {import}"),
                    );
                    continue;
                }
            };
            result.node(kind, &key, AdapterLanguage::Go);
            result.edge(
                member,
                (kind, &key),
                AdapterEdgeKind::Import,
                AdapterEdgePrecision::Confirmed,
            );
        }
    }
    result
}

pub fn is_go_input(path: &str) -> bool {
    is_go_source(path) || (file_name(path) == "go.mod" && !is_ignored(path))
}

fn is_go_source(path: &str) -> bool {
    extension(path) == "go" && !is_ignored(path)
}

fn is_ignored(path: &str) -> bool {
    let directory = parent_directory(path);
    !directory.is_empty()
        && directory.split('/').any(|segment| {
            segment == "testdata" || segment.starts_with('.') || segment.starts_with('_')
        })
}

impl GoIndex {
    fn owning_module(&self, directory: &str) -> Option<&GoModule> {
        self.modules
            .iter()
            .find(|module| is_within(&module.directory, directory))
    }

    fn package_key(&self, directory: &str) -> String {
        let Some(module) = self.owning_module(directory) else {
            return if directory.is_empty() {
                "go:.".to_owned()
            } else {
                format!("go:{directory}")
            };
        };
        let relative = directory
            .strip_prefix(module.directory.as_str())
            .unwrap_or(directory)
            .trim_start_matches('/');
        if relative.is_empty() {
            format!("go:{}", module.path)
        } else {
            format!("go:{}/{relative}", module.path)
        }
    }

    fn resolve(&self, importer: Option<&GoModule>, import: &str) -> GoTarget {
        let replaced = importer.into_iter().flat_map(|module| {
            module
                .replacements
                .iter()
                .map(|(old, local)| (old.as_str(), local.as_str()))
        });
        let modules = self
            .prefixes
            .iter()
            .map(|(path, directory)| (path.as_str(), directory.as_str()));
        let Some(directory) = replaced.chain(modules).find_map(|(prefix, directory)| {
            module_relative(import, prefix).map(|rest| join(directory, rest))
        }) else {
            return GoTarget::External;
        };
        match directory {
            Some(directory) if self.package_directories.contains(&directory) => {
                GoTarget::Package(directory)
            }
            Some(_) | None => GoTarget::Missing,
        }
    }
}

fn module_relative<'a>(import: &'a str, prefix: &str) -> Option<&'a str> {
    if import == prefix {
        return Some("");
    }
    import.strip_prefix(prefix)?.strip_prefix('/')
}

fn parse_go_mod(directory: &str, content: &str) -> Result<GoModule, String> {
    let mut path = None;
    let mut replacements = Vec::new();
    let mut in_replace_block = false;
    for line in content.lines() {
        let line = line.split("//").next().unwrap_or_default().trim();
        if in_replace_block {
            if line == ")" {
                in_replace_block = false;
            } else {
                replacements.extend(parse_replace(directory, line));
            }
            continue;
        }
        if let Some(rest) = directive(line, "module") {
            path = rest.split_whitespace().next().map(unquote);
        } else if let Some(rest) = directive(line, "replace") {
            if rest == "(" {
                in_replace_block = true;
            } else {
                replacements.extend(parse_replace(directory, rest));
            }
        }
    }
    let path = path.ok_or_else(|| "go.mod has no module directive".to_owned())?;
    replacements.sort_by_key(|(old, _): &(String, String)| std::cmp::Reverse(old.len()));
    Ok(GoModule {
        directory: directory.to_owned(),
        path: path.to_owned(),
        replacements,
    })
}

fn directive<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(keyword)?;
    (rest.is_empty() || rest.starts_with([' ', '\t', '('])).then(|| rest.trim())
}

fn parse_replace(directory: &str, specification: &str) -> Option<(String, String)> {
    let (old, new) = specification.split_once("=>")?;
    let old = unquote(old.split_whitespace().next()?);
    let new = unquote(new.split_whitespace().next()?);
    let local = new == "." || new == ".." || new.starts_with("./") || new.starts_with("../");
    if !local {
        return None;
    }
    Some((old.to_owned(), join(directory, new)?))
}

fn unquote(value: &str) -> &str {
    value.trim_matches(['"', '`'])
}

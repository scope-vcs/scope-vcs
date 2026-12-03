use crate::{
    go_source::{go_imports, go_package_name},
    paths::{depth, extension, file_name, is_within, join, parent_directory},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult, MAX_SOURCE_BYTES,
    },
};
use std::collections::{BTreeMap, BTreeSet};

const GO_MAIN_PACKAGE_ENTRY: &str = "go package main";

#[derive(Clone, Debug, PartialEq, Eq)]
struct GoModule {
    directory: String,
    path: String,
    requirements: BTreeMap<String, String>,
    replacements: Vec<GoReplacement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GoReplacement {
    module: String,
    version: Option<String>,
    directory: String,
}

enum GoReplacementUse<'m> {
    Applies {
        directory: &'m str,
        relative: &'m str,
    },
    VersionUnknown {
        module: &'m str,
        version: &'m str,
    },
}

enum GoTarget {
    Package(String),
    Missing,
    External,
    Ambiguous(Vec<String>),
    VersionDependentReplacement { module: String, version: String },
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
    prefixes.sort_by(|left, right| {
        right
            .0
            .len()
            .cmp(&left.0.len())
            .then_with(|| left.cmp(right))
    });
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
        let package = package_key(directory);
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
                GoTarget::Package(target) => (AdapterNodeKind::Package, package_key(&target)),
                GoTarget::External => (AdapterNodeKind::External, import.to_owned()),
                GoTarget::Missing => {
                    result.gap(
                        &file.path,
                        format!("unresolved Go package import: {import}"),
                    );
                    continue;
                }
                GoTarget::Ambiguous(directories) => {
                    result.gap(
                        &file.path,
                        format!(
                            "ambiguous Go package import: {import} matches modules in {}",
                            directories.join(", ")
                        ),
                    );
                    continue;
                }
                GoTarget::VersionDependentReplacement { module, version } => {
                    result.gap(
                        &file.path,
                        format!(
                            "version-constrained Go replace directive for {module} {version} applies only if that version is selected; go.mod does not require it"
                        ),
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

    fn resolve(&self, importer: Option<&GoModule>, import: &str) -> GoTarget {
        if let Some(replacement) = importer.and_then(|module| module.replacement(import)) {
            return match replacement {
                GoReplacementUse::Applies {
                    directory,
                    relative,
                } => self.package(directory, relative),
                GoReplacementUse::VersionUnknown { module, version } => {
                    GoTarget::VersionDependentReplacement {
                        module: module.to_owned(),
                        version: version.to_owned(),
                    }
                }
            };
        }
        let mut matching = self
            .prefixes
            .iter()
            .filter_map(|(path, directory)| {
                module_relative(import, path).map(|rest| (path, directory, rest))
            })
            .peekable();
        let Some(&(longest, _, _)) = matching.peek() else {
            return GoTarget::External;
        };
        let candidates = matching
            .take_while(|(path, _, _)| *path == longest)
            .collect::<Vec<_>>();
        let owned = candidates.iter().find(|(_, directory, _)| {
            importer.is_some_and(|module| module.directory == **directory)
        });
        match (owned, candidates.as_slice()) {
            (Some((_, directory, rest)), _) | (None, [(_, directory, rest)]) => {
                self.package(directory, rest)
            }
            (None, _) => GoTarget::Ambiguous(
                candidates
                    .iter()
                    .map(|(_, directory, _)| module_directory_label(directory).to_owned())
                    .collect(),
            ),
        }
    }

    fn package(&self, module_directory: &str, relative: &str) -> GoTarget {
        match join(module_directory, relative) {
            Some(directory) if self.package_directories.contains(&directory) => {
                GoTarget::Package(directory)
            }
            Some(_) | None => GoTarget::Missing,
        }
    }
}

impl GoModule {
    fn replacement<'m>(&'m self, import: &'m str) -> Option<GoReplacementUse<'m>> {
        self.replacements.iter().find_map(|replacement| {
            let relative = module_relative(import, &replacement.module)?;
            let applies = GoReplacementUse::Applies {
                directory: &replacement.directory,
                relative,
            };
            let required = self.requirements.get(&replacement.module);
            match (&replacement.version, required) {
                (None, _) => Some(applies),
                (Some(version), Some(required)) if version == required => Some(applies),
                (Some(_), Some(_)) => None,
                (Some(version), None) => Some(GoReplacementUse::VersionUnknown {
                    module: &replacement.module,
                    version,
                }),
            }
        })
    }
}

fn package_key(directory: &str) -> String {
    format!("go:{}", module_directory_label(directory))
}

fn module_directory_label(directory: &str) -> &str {
    if directory.is_empty() { "." } else { directory }
}

fn module_relative<'a>(import: &'a str, prefix: &str) -> Option<&'a str> {
    if import == prefix {
        return Some("");
    }
    import.strip_prefix(prefix)?.strip_prefix('/')
}

fn parse_go_mod(directory: &str, content: &str) -> Result<GoModule, String> {
    let mut path = None;
    let mut requirements = BTreeMap::new();
    let mut replacements = Vec::new();
    let mut block = None;
    for line in content.lines() {
        let line = line.split("//").next().unwrap_or_default().trim();
        let (keyword, specification) = match block {
            Some(_) if line == ")" => {
                block = None;
                continue;
            }
            Some(keyword) => (keyword, line),
            None => {
                let Some((keyword, rest)) = ["module", "require", "replace"]
                    .into_iter()
                    .find_map(|keyword| directive(line, keyword).map(|rest| (keyword, rest)))
                else {
                    continue;
                };
                if rest == "(" && keyword != "module" {
                    block = Some(keyword);
                    continue;
                }
                (keyword, rest)
            }
        };
        match keyword {
            "module" => path = specification.split_whitespace().next().map(unquote),
            "require" => requirements.extend(parse_require(specification)),
            _ => replacements.extend(parse_replace(directory, specification)),
        }
    }
    let path = path.ok_or_else(|| "go.mod has no module directive".to_owned())?;
    replacements.sort_by_key(|replacement: &GoReplacement| {
        (
            std::cmp::Reverse(replacement.module.len()),
            replacement.version.is_none(),
        )
    });
    Ok(GoModule {
        directory: directory.to_owned(),
        path: path.to_owned(),
        requirements,
        replacements,
    })
}

fn directive<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(keyword)?;
    (rest.is_empty() || rest.starts_with([' ', '\t', '('])).then(|| rest.trim())
}

fn parse_require(specification: &str) -> Option<(String, String)> {
    let mut fields = specification.split_whitespace().map(unquote);
    let module = fields.next()?;
    let version = fields.next()?;
    Some((module.to_owned(), version.to_owned()))
}

fn parse_replace(directory: &str, specification: &str) -> Option<GoReplacement> {
    let (old, new) = specification.split_once("=>")?;
    let mut old = old.split_whitespace().map(unquote);
    let module = old.next()?;
    let version = old.next().map(ToOwned::to_owned);
    let new = unquote(new.split_whitespace().next()?);
    let local = new == "." || new == ".." || new.starts_with("./") || new.starts_with("../");
    if !local {
        return None;
    }
    Some(GoReplacement {
        module: module.to_owned(),
        version,
        directory: join(directory, new)?,
    })
}

fn unquote(value: &str) -> &str {
    value.trim_matches(['"', '`'])
}

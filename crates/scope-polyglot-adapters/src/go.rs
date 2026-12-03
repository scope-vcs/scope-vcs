use crate::{
    go_embed::link_go_embeds,
    go_replace::{GoReplaceTarget, GoReplacement, GoReplacementUse, grouped, replacement},
    go_source::{go_build_ignored, go_imports, go_package_name},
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
struct GoWorkspace {
    directory: String,
    modules: BTreeSet<String>,
    replacements: Vec<GoReplacement>,
}

#[derive(PartialEq, Eq)]
enum GoTarget {
    Package(String),
    Missing,
    External,
    Ambiguous(Vec<String>),
    AmbiguousWorkspaces(Vec<String>),
    VersionDependentReplacement {
        module: String,
        version: String,
        reason: &'static str,
    },
    ConflictingReplacements {
        module: String,
        targets: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoFileRole {
    Production,
    InternalTest,
    ExternalTest,
    BuildIgnored,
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
    workspaces: Vec<GoWorkspace>,
    prefixes: Vec<(String, String)>,
    package_directories: BTreeSet<String>,
    vendor_roots: BTreeSet<String>,
}

pub fn analyze_go(
    files: &[AdapterInputFile],
    tracked_paths: &BTreeSet<String>,
    edge_budget: usize,
) -> AdapterResult {
    let mut result = AdapterResult::with_edge_budget(edge_budget);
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
    let mut workspaces = Vec::new();
    for file in files
        .iter()
        .filter(|file| file_name(&file.path) == "go.work" && !is_ignored(&file.path))
    {
        let Some(content) = file.content.as_deref() else {
            result.gap(&file.path, "go.work content is not materialized");
            continue;
        };
        workspaces.push(parse_go_work(parent_directory(&file.path), content));
    }
    workspaces.sort_by(|left, right| {
        depth(&right.directory)
            .cmp(&depth(&left.directory))
            .then_with(|| left.directory.cmp(&right.directory))
    });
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
    let build_ignored = files
        .iter()
        .filter(|file| is_go_source(&file.path))
        .filter(|file| file.content.as_deref().is_some_and(go_build_ignored))
        .map(|file| file.path.as_str())
        .collect::<BTreeSet<_>>();
    let index = GoIndex {
        modules,
        workspaces,
        prefixes,
        package_directories: tracked_paths
            .iter()
            .filter(|path| is_go_source(path) && !build_ignored.contains(path.as_str()))
            .map(|path| parent_directory(path).to_owned())
            .collect(),
        vendor_roots: tracked_paths
            .iter()
            .filter_map(|path| vendor_root(path))
            .collect(),
    };
    for file in files.iter().filter(|file| is_go_source(&file.path)) {
        if result.edge_budget_exhausted() {
            break;
        }
        let Some(content) = result.source(file, AdapterLanguage::Go, MAX_SOURCE_BYTES) else {
            continue;
        };
        let role = if build_ignored.contains(file.path.as_str()) {
            GoFileRole::BuildIgnored
        } else {
            GoFileRole::of(&file.path, go_package_name(content))
        };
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
            GoFileRole::ExternalTest | GoFileRole::BuildIgnored => [None, None],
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
        let imports = go_imports(content);
        if imports.contains(&"embed") {
            link_go_embeds(&mut result, &file.path, content, tracked_paths);
        }
        let importer = index.owning_module(directory);
        for import in imports.into_iter().filter(|path| *path != "C") {
            if result.edge_budget_exhausted() {
                break;
            }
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
                GoTarget::AmbiguousWorkspaces(directories) => {
                    result.gap(
                        &file.path,
                        format!(
                            "ambiguous Go package import: {import} resolves differently in go.work workspaces {}",
                            directories.join(", ")
                        ),
                    );
                    continue;
                }
                GoTarget::VersionDependentReplacement {
                    module,
                    version,
                    reason,
                } => {
                    result.gap(
                        &file.path,
                        format!(
                            "version-constrained Go replace directive for {module} {version} applies only if that version is selected; {reason}"
                        ),
                    );
                    continue;
                }
                GoTarget::ConflictingReplacements { module, targets } => {
                    result.gap(
                        &file.path,
                        format!(
                            "conflicting Go replace directives for {module} in workspace modules: {}; add a go.work replace to choose one",
                            targets.join(", ")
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
    is_go_source(path) || (matches!(file_name(path), "go.mod" | "go.work") && !is_ignored(path))
}

fn is_go_source(path: &str) -> bool {
    extension(path) == "go" && !is_ignored(path)
}

fn is_ignored(path: &str) -> bool {
    path.split('/').any(|segment| {
        segment == "testdata" || segment.starts_with('.') || segment.starts_with('_')
    })
}

impl GoIndex {
    fn owning_module(&self, directory: &str) -> Option<&GoModule> {
        self.modules
            .iter()
            .find(|module| is_within(&module.directory, directory))
    }

    fn workspaces(&self, module: &GoModule) -> Vec<&GoWorkspace> {
        let listing = self
            .workspaces
            .iter()
            .filter(|workspace| workspace.modules.contains(&module.directory));
        match listing
            .clone()
            .find(|workspace| is_within(&workspace.directory, &module.directory))
        {
            Some(ancestor) => vec![ancestor],
            None => listing.collect(),
        }
    }

    fn resolve(&self, importer: Option<&GoModule>, import: &str) -> GoTarget {
        let Some(module) = importer else {
            return self
                .longest_module(None, import, |_| true)
                .unwrap_or(GoTarget::External);
        };
        match self.workspaces(module).as_slice() {
            [] => self
                .vendored(&module.directory, module, import, |directory| {
                    directory == module.directory
                })
                .unwrap_or_else(|| self.resolve_in_module(module, import)),
            [workspace] => self
                .vendored_in_workspace(module, workspace, import)
                .unwrap_or_else(|| self.resolve_in_workspace(module, workspace, import)),
            workspaces => {
                let mut targets = workspaces
                    .iter()
                    .map(|workspace| {
                        self.vendored_in_workspace(module, workspace, import)
                            .unwrap_or_else(|| self.resolve_in_workspace(module, workspace, import))
                    })
                    .collect::<Vec<_>>();
                targets.dedup();
                match targets.pop() {
                    Some(target) if targets.is_empty() => target,
                    Some(_) | None => GoTarget::AmbiguousWorkspaces(
                        workspaces
                            .iter()
                            .map(|workspace| {
                                module_directory_label(&workspace.directory).to_owned()
                            })
                            .collect(),
                    ),
                }
            }
        }
    }

    fn vendored_in_workspace(
        &self,
        module: &GoModule,
        workspace: &GoWorkspace,
        import: &str,
    ) -> Option<GoTarget> {
        self.vendored(&workspace.directory, module, import, |directory| {
            workspace.modules.contains(directory)
        })
    }

    fn vendored(
        &self,
        root: &str,
        importer: &GoModule,
        import: &str,
        main_module: impl Fn(&str) -> bool,
    ) -> Option<GoTarget> {
        if !self.vendor_roots.contains(root) {
            return None;
        }
        if let Some(target) = self.longest_module(Some(importer), import, main_module) {
            return Some(target);
        }
        join(root, &format!("vendor/{import}"))
            .filter(|directory| self.package_directories.contains(directory))
            .map(GoTarget::Package)
    }

    fn resolve_in_workspace(
        &self,
        module: &GoModule,
        workspace: &GoWorkspace,
        import: &str,
    ) -> GoTarget {
        let members = || {
            self.modules
                .iter()
                .filter(|candidate| workspace.modules.contains(&candidate.directory))
        };
        let required = |path: &str| {
            members()
                .filter_map(|candidate| candidate.requirements.get(path))
                .map(String::as_str)
                .collect()
        };
        let unrequired = "no workspace module requires it";
        let overrides = grouped(&workspace.replacements);
        if let Some(replacement) = replacement(&overrides, import, required, unrequired) {
            return self.replaced(replacement);
        }
        if let Some(target) = self.longest_module(Some(module), import, |directory| {
            workspace.modules.contains(directory)
        }) {
            return target;
        }
        let declared = grouped(members().flat_map(|member| &member.replacements));
        if let Some(replacement) = replacement(&declared, import, required, unrequired) {
            return self.replaced(replacement);
        }
        self.longest_module(Some(module), import, |_| true)
            .unwrap_or(GoTarget::External)
    }

    fn resolve_in_module(&self, module: &GoModule, import: &str) -> GoTarget {
        let declared = grouped(&module.replacements);
        let required = |path: &str| {
            module
                .requirements
                .get(path)
                .map(String::as_str)
                .into_iter()
                .collect()
        };
        if let Some(replacement) =
            replacement(&declared, import, required, "go.mod does not require it")
        {
            return self.replaced(replacement);
        }
        self.longest_module(Some(module), import, |_| true)
            .unwrap_or(GoTarget::External)
    }

    fn replaced(&self, replacement: GoReplacementUse) -> GoTarget {
        match replacement {
            GoReplacementUse::Applies {
                target: GoReplaceTarget::Local(directory),
                relative,
            } => self.package(directory, relative),
            GoReplacementUse::Applies {
                target: GoReplaceTarget::Remote(_),
                ..
            } => GoTarget::External,
            GoReplacementUse::VersionUnknown {
                module,
                version,
                reason,
            } => GoTarget::VersionDependentReplacement {
                module: module.to_owned(),
                version: version.to_owned(),
                reason,
            },
            GoReplacementUse::Conflict { module, targets } => GoTarget::ConflictingReplacements {
                module: module.to_owned(),
                targets: targets
                    .into_iter()
                    .map(|target| match target {
                        GoReplaceTarget::Local(directory) => module_directory_label(directory),
                        GoReplaceTarget::Remote(module) => module,
                    })
                    .map(ToOwned::to_owned)
                    .collect(),
            },
        }
    }

    fn longest_module(
        &self,
        importer: Option<&GoModule>,
        import: &str,
        eligible: impl Fn(&str) -> bool,
    ) -> Option<GoTarget> {
        let mut matching = self
            .prefixes
            .iter()
            .filter(|(_, directory)| eligible(directory))
            .filter_map(|(path, directory)| {
                module_relative(import, path).map(|rest| (path, directory, rest))
            })
            .peekable();
        let &(longest, _, _) = matching.peek()?;
        let candidates = matching
            .take_while(|(path, _, _)| *path == longest)
            .collect::<Vec<_>>();
        let owned = candidates.iter().find(|(_, directory, _)| {
            importer.is_some_and(|module| module.directory == **directory)
        });
        Some(match (owned, candidates.as_slice()) {
            (Some((_, directory, rest)), _) | (None, [(_, directory, rest)]) => {
                self.package(directory, rest)
            }
            (None, _) => GoTarget::Ambiguous(
                candidates
                    .iter()
                    .map(|(_, directory, _)| module_directory_label(directory).to_owned())
                    .collect(),
            ),
        })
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

fn vendor_root(path: &str) -> Option<String> {
    let manifest = path.strip_suffix("vendor/modules.txt")?;
    match manifest.strip_suffix('/') {
        Some(root) => Some(root.to_owned()),
        None => manifest.is_empty().then(String::new),
    }
}

fn package_key(directory: &str) -> String {
    format!("go:{}", module_directory_label(directory))
}

fn module_directory_label(directory: &str) -> &str {
    if directory.is_empty() { "." } else { directory }
}

pub(crate) fn module_relative<'a>(import: &'a str, prefix: &str) -> Option<&'a str> {
    if import == prefix {
        return Some("");
    }
    import.strip_prefix(prefix)?.strip_prefix('/')
}

fn parse_go_mod(directory: &str, content: &str) -> Result<GoModule, String> {
    let mut path = None;
    let mut requirements = BTreeMap::new();
    let mut replacements = Vec::new();
    for (keyword, specification) in directives(content, &["module", "require", "replace"]) {
        match keyword {
            "module" => path = specification.split_whitespace().next().map(unquote),
            "require" => requirements.extend(parse_require(specification)),
            _ => replacements.extend(parse_replace(directory, specification)),
        }
    }
    let path = path.ok_or_else(|| "go.mod has no module directive".to_owned())?;
    Ok(GoModule {
        directory: directory.to_owned(),
        path: path.to_owned(),
        requirements,
        replacements,
    })
}

fn parse_go_work(directory: &str, content: &str) -> GoWorkspace {
    let mut modules = BTreeSet::new();
    let mut replacements = Vec::new();
    for (keyword, specification) in directives(content, &["use", "replace"]) {
        match keyword {
            "use" => modules.extend(
                specification
                    .split_whitespace()
                    .next()
                    .map(unquote)
                    .filter(|path| !path.starts_with('/'))
                    .and_then(|path| join(directory, path)),
            ),
            _ => replacements.extend(parse_replace(directory, specification)),
        }
    }
    GoWorkspace {
        directory: directory.to_owned(),
        modules,
        replacements,
    }
}

fn directives<'c>(content: &'c str, keywords: &[&'static str]) -> Vec<(&'static str, &'c str)> {
    let mut found = Vec::new();
    let mut block = None;
    for line in content.lines() {
        let line = line.split("//").next().unwrap_or_default().trim();
        match block {
            Some(_) if line == ")" => block = None,
            Some(keyword) => found.push((keyword, line)),
            None => {
                let Some((keyword, rest)) = keywords
                    .iter()
                    .find_map(|&keyword| directive(line, keyword).map(|rest| (keyword, rest)))
                else {
                    continue;
                };
                if rest == "(" && keyword != "module" {
                    block = Some(keyword);
                } else {
                    found.push((keyword, rest));
                }
            }
        }
    }
    found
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
    let mut new = new.split_whitespace().map(unquote);
    let path = new.next()?;
    let local = path == "." || path == ".." || path.starts_with("./") || path.starts_with("../");
    let target = if local {
        GoReplaceTarget::Local(join(directory, path)?)
    } else {
        GoReplaceTarget::Remote(new.fold(path.to_owned(), |label, version| {
            format!("{label} {version}")
        }))
    };
    Some(GoReplacement {
        module: module.to_owned(),
        version,
        target,
    })
}

fn unquote(value: &str) -> &str {
    value.trim_matches(['"', '`'])
}

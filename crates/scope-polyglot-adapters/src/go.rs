use crate::{
    go_assembly::link_go_non_go_members,
    go_embed::link_go_embeds,
    go_manifest::{parse_go_mod, parse_go_work},
    go_resolve::{GoIndex, GoResolver, GoTarget, GoVendorManifest},
    go_source::{go_build_ignored, go_imports, go_package_name},
    paths::{depth, extension, file_name, parent_directory},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult, MAX_SOURCE_BYTES,
    },
};
use std::collections::{BTreeMap, BTreeSet};

const GO_MAIN_PACKAGE_ENTRY: &str = "go package main";
const CGO_PSEUDO_PACKAGE: &str = "C";
const CGO_COVERAGE_GAP: &str =
    "cgo import \"C\" may reference native C sources or headers not analyzed by the Go adapter";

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

pub fn analyze_go(
    files: &[AdapterInputFile],
    tracked_paths: &BTreeSet<String>,
    edge_budget: usize,
) -> AdapterResult {
    let mut result = AdapterResult::with_edge_budget(edge_budget);
    if !tracked_paths.iter().any(|path| is_go_input(path))
        && !files.iter().any(|file| is_go_input(&file.path))
    {
        return result;
    }
    let contents = files
        .iter()
        .map(|file| (file.path.as_str(), file.content.as_deref()))
        .collect::<BTreeMap<_, _>>();
    let mut modules = Vec::new();
    for file in files
        .iter()
        .filter(|file| file_name(&file.path) == "go.mod" && is_go_input(&file.path))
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
        .filter(|file| file_name(&file.path) == "go.work" && is_go_input(&file.path))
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
    let build_ignored = files
        .iter()
        .filter(|file| is_go_source(&file.path))
        .filter(|file| file.content.as_deref().is_some_and(go_build_ignored))
        .map(|file| file.path.as_str())
        .collect::<BTreeSet<_>>();
    let index = GoIndex {
        modules,
        workspaces,
        package_directories: tracked_paths
            .iter()
            .filter(|path| is_go_source(path) && !build_ignored.contains(path.as_str()))
            .map(|path| parent_directory(path).to_owned())
            .collect(),
        module_roots: tracked_paths
            .iter()
            .filter(|path| file_name(path) == "go.mod" && !is_ignored(path))
            .map(|path| parent_directory(path).to_owned())
            .collect(),
        vendor_manifests: tracked_paths
            .iter()
            .flat_map(|path| vendor_directories(path))
            .map(|root| (root.to_owned(), GoVendorManifest::Unlisted))
            .chain(tracked_paths.iter().filter_map(|path| {
                let root = vendor_root(path)?;
                let content = contents.get(path.as_str()).copied().flatten();
                let manifest = GoVendorManifest::parse(&root, content);
                Some((root, manifest))
            }))
            .collect(),
    };
    let main_modules = files
        .iter()
        .filter(|file| {
            is_go_source(&file.path)
                && !build_ignored.contains(file.path.as_str())
                && GoFileRole::of(&file.path, None) == GoFileRole::Production
                && !is_wildcard_excluded(parent_directory(&file.path))
                && file.content.as_deref().and_then(go_package_name) == Some("main")
        })
        .filter_map(|file| index.owning_module(parent_directory(&file.path)))
        .collect::<BTreeSet<_>>();
    link_go_non_go_members(
        &mut result,
        files,
        tracked_paths,
        &index
            .package_directories
            .iter()
            .filter(|directory| !is_wildcard_excluded(directory))
            .cloned()
            .collect(),
    );
    let mut excluded_sources = BTreeMap::<&str, Vec<&AdapterInputFile>>::new();
    let mut sources = Vec::new();
    for file in files.iter().filter(|file| is_go_source(&file.path)) {
        let directory = parent_directory(&file.path);
        if is_wildcard_excluded(directory) {
            excluded_sources.entry(directory).or_default().push(file);
        } else {
            sources.push(file);
        }
    }
    let mut imported_excluded = BTreeSet::new();
    let mut resolver = GoResolver::new(&index, &main_modules);
    let mut next = 0;
    while let Some(file) = sources.get(next).copied() {
        next += 1;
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
        if imports
            .iter()
            .any(|import| matches!(import, Ok(path) if path == "embed"))
        {
            link_go_embeds(&mut result, &file.path, content, tracked_paths);
        }
        let importer = index.owning_module(directory);
        for import in imports {
            if result.edge_budget_exhausted() {
                break;
            }
            let import = match &import {
                Ok(path) => path.as_ref(),
                Err(literal) => {
                    result.gap(
                        &file.path,
                        format!("undecodable Go import path literal: \"{literal}\""),
                    );
                    continue;
                }
            };
            if import == CGO_PSEUDO_PACKAGE {
                result.gap(&file.path, CGO_COVERAGE_GAP);
                continue;
            }
            let (kind, key) = match resolver.resolve(importer, import) {
                GoTarget::Package(target) => {
                    if let Some(imported) = excluded_sources.remove(target.as_str()) {
                        sources.extend(imported);
                        imported_excluded.insert(target.clone());
                    }
                    (AdapterNodeKind::Package, package_key(&target))
                }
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
                GoTarget::AmbiguousBuilds(contexts) => {
                    result.gap(
                        &file.path,
                        format!(
                            "ambiguous Go package import: {import} resolves differently in the builds that use this module: {}",
                            contexts.join(", ")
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
                GoTarget::UnreadableVendorManifest(root) => {
                    result.gap(
                        &file.path,
                        format!(
                            "Go package import {import} may resolve through vendor/modules.txt in {root}, which is not materialized"
                        ),
                    );
                    continue;
                }
                GoTarget::InconsistentVendorTree(root) => {
                    result.gap(
                        &file.path,
                        format!(
                            "Go package import {import} cannot build because the vendor directory in {root} has no vendor/modules.txt for the requirements or replacements in go.mod"
                        ),
                    );
                    continue;
                }
                GoTarget::InconsistentVendorManifest(root) => {
                    result.gap(
                        &file.path,
                        format!(
                            "Go package import {import} cannot build because vendor/modules.txt in {root} is inconsistent with the module requirements or replacements"
                        ),
                    );
                    continue;
                }
                GoTarget::UnlistedVendorPackage(root) => {
                    result.gap(
                        &file.path,
                        format!(
                            "Go package import {import} cannot build because vendor/modules.txt in {root} does not list it, and Go 1.23 and later ignore unlisted vendored packages"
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
    link_go_non_go_members(&mut result, files, tracked_paths, &imported_excluded);
    result
}

pub fn is_go_input(path: &str) -> bool {
    !is_ignored(path)
        && (matches!(extension(path).as_str(), "go" | "s" | "h")
            || !is_wildcard_excluded(parent_directory(path))
                && (matches!(file_name(path), "go.mod" | "go.work") || vendor_root(path).is_some()))
}

pub fn is_go_size_limited_input(path: &str) -> bool {
    is_go_input(path) && (extension(path) == "h" || vendor_root(path).is_some())
}

fn is_go_source(path: &str) -> bool {
    extension(path) == "go" && !is_ignored(path)
}

pub(crate) fn is_ignored(path: &str) -> bool {
    file_name(path).starts_with(['.', '_'])
        || parent_directory(path)
            .split('/')
            .any(|segment| segment.starts_with('.'))
}

fn is_wildcard_excluded(directory: &str) -> bool {
    directory
        .split('/')
        .any(|segment| segment == "testdata" || segment.starts_with('_'))
}

fn vendor_directories(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices("vendor/")
        .filter(|(start, _)| *start == 0 || path.as_bytes()[start - 1] == b'/')
        .map(|(start, _)| path[..start].strip_suffix('/').unwrap_or_default())
}

fn vendor_root(path: &str) -> Option<String> {
    let manifest = path.strip_suffix("vendor/modules.txt")?;
    match manifest.strip_suffix('/') {
        Some(root) => Some(root.to_owned()),
        None => manifest.is_empty().then(String::new),
    }
}

pub(crate) fn package_key(directory: &str) -> String {
    format!("go:{}", module_directory_label(directory))
}

pub(crate) fn module_directory_label(directory: &str) -> &str {
    if directory.is_empty() { "." } else { directory }
}

pub(crate) fn module_relative<'a>(import: &'a str, prefix: &str) -> Option<&'a str> {
    if import == prefix {
        return Some("");
    }
    import.strip_prefix(prefix)?.strip_prefix('/')
}

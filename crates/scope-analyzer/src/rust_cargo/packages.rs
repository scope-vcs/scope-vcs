use super::cargo_manifest::{
    BuildScript, CargoManifest, DependencyKind, DependencyLocation, DependencySpec, PackageSection,
    TargetSpec, WorkspaceSection, parse_manifest,
};
use crate::{
    model::{EdgeKind, EdgePrecision, GraphBuilder, GraphNode, cargo_package_id},
    paths,
    snapshot::Snapshot,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MANIFEST_FILE: &str = "Cargo.toml";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum TargetKind {
    Lib,
    Bin,
    Test,
    Bench,
    Example,
    BuildScript,
}

pub(crate) type Externs = Arc<BTreeMap<String, String>>;

#[derive(Clone, Debug)]
pub(crate) struct CrateRoot {
    pub(crate) file: String,
    pub(crate) package_dir: String,
    pub(crate) externs: Externs,
    pub(crate) test_externs: Externs,
}

impl CrateRoot {
    pub(crate) fn externs(&self, test_only: bool) -> &Externs {
        if test_only {
            &self.test_externs
        } else {
            &self.externs
        }
    }
}

struct Workspace {
    dir: String,
    section: WorkspaceSection,
    members: BTreeSet<String>,
}

struct Package {
    manifest_path: String,
    dir: String,
    section: PackageSection,
    workspace: Option<usize>,
    lib_file: Option<String>,
}

impl Package {
    fn id(&self) -> String {
        cargo_package_id(&self.section.name)
    }

    fn lib_name(&self) -> String {
        self.section
            .lib
            .as_ref()
            .and_then(|lib| lib.name.clone())
            .unwrap_or_else(|| self.section.name.clone())
            .replace('-', "_")
    }
}

pub(crate) fn analyze_packages(snapshot: &Snapshot, graph: &mut GraphBuilder) -> Vec<CrateRoot> {
    let manifests = load_manifests(snapshot, graph);
    let workspaces: Vec<Workspace> = manifests
        .iter()
        .filter_map(|(path, manifest)| {
            let section = manifest.workspace.clone()?;
            Some(resolve_workspace(snapshot, graph, path, section))
        })
        .collect();
    let packages = collect_packages(snapshot, graph, &workspaces, manifests);
    let by_dir: BTreeMap<&str, &Package> = packages
        .iter()
        .map(|package| (package.dir.as_str(), package))
        .collect();
    let mut roots = Vec::new();
    for package in &packages {
        graph.node(GraphNode::cargo_package(
            &package.section.name,
            &package.manifest_path,
        ));
    }
    for package in &packages {
        let externs = package_dependencies(graph, &workspaces, &by_dir, package);
        roots.extend(package_roots(snapshot, graph, package, &externs));
    }
    roots
}

fn load_manifests(snapshot: &Snapshot, graph: &mut GraphBuilder) -> Vec<(String, CargoManifest)> {
    let mut manifests = Vec::new();
    for path in snapshot.files_named(MANIFEST_FILE) {
        match snapshot
            .read(path)
            .and_then(|source| parse_manifest(&source))
        {
            Ok(manifest) => {
                graph.analyzed(path);
                manifests.push((path.to_owned(), manifest));
            }
            Err(reason) => graph.gap(path, format!("Cargo manifest was not analyzed: {reason}")),
        }
    }
    manifests
}

fn resolve_workspace(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    manifest_path: &str,
    section: WorkspaceSection,
) -> Workspace {
    let dir = paths::parent(manifest_path).to_owned();
    let excluded: BTreeSet<String> = section
        .exclude
        .iter()
        .filter_map(|pattern| paths::join(&dir, pattern))
        .collect();
    let mut members = BTreeSet::new();
    for pattern in &section.members {
        let Some(joined) = paths::join(&dir, pattern) else {
            graph.gap(
                manifest_path,
                format!("Workspace member {pattern:?} escapes the snapshot."),
            );
            continue;
        };
        let is_glob = pattern.contains(['*', '?', '[']);
        for member in expand_directories(snapshot, &joined) {
            let manifest = manifest_in(&member);
            if excluded
                .iter()
                .any(|exclude| paths::within(exclude, &member))
            {
                continue;
            }
            if snapshot.contains_file(&manifest) {
                members.insert(member);
            } else if !is_glob {
                graph.gap(
                    manifest_path,
                    format!("Workspace member manifest is missing from the snapshot: {manifest}"),
                );
            }
        }
    }
    for pattern in &section.default_members {
        let resolved = paths::join(&dir, pattern);
        if resolved.as_ref().is_none_or(|member| {
            !members.contains(member) && !(member == &dir && snapshot.contains_file(manifest_path))
        }) {
            graph.gap(
                manifest_path,
                format!("Workspace default member {pattern:?} is not a workspace member."),
            );
        }
    }
    Workspace {
        dir,
        section,
        members,
    }
}

fn expand_directories(snapshot: &Snapshot, pattern: &str) -> Vec<String> {
    if !pattern.contains(['*', '?', '[']) {
        return vec![pattern.to_owned()];
    }
    let mut matches = vec![String::new()];
    for segment in pattern.split('/') {
        let mut next = Vec::new();
        for directory in &matches {
            if segment.contains(['*', '?']) {
                next.extend(
                    snapshot
                        .subdirectories(directory)
                        .filter(|child| {
                            paths::glob_segment_matches(segment, paths::file_name(child))
                        })
                        .map(str::to_owned),
                );
            } else if let Some(child) = paths::join(directory, segment) {
                next.push(child);
            }
        }
        matches = next;
    }
    matches
}

fn manifest_in(dir: &str) -> String {
    paths::join(dir, MANIFEST_FILE).unwrap_or_else(|| MANIFEST_FILE.to_owned())
}

fn collect_packages(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    workspaces: &[Workspace],
    manifests: Vec<(String, CargoManifest)>,
) -> Vec<Package> {
    let mut names = BTreeMap::new();
    let mut packages = Vec::new();
    for (manifest_path, manifest) in manifests {
        let Some(section) = manifest.package else {
            continue;
        };
        if let Some(existing) = names.get(&section.name) {
            graph.gap(
                &manifest_path,
                format!(
                    "Cargo package {} is already declared by {existing}; this package was not analyzed.",
                    section.name
                ),
            );
            continue;
        }
        names.insert(section.name.clone(), manifest_path.clone());
        let dir = paths::parent(&manifest_path).to_owned();
        let workspace = owning_workspace(graph, workspaces, &manifest_path, &dir, &section);
        let lib_file = match &section.lib {
            Some(TargetSpec {
                path: Some(path), ..
            }) => paths::join(&dir, path),
            Some(TargetSpec { path: None, .. }) => paths::join(&dir, "src/lib.rs"),
            None => paths::join(&dir, "src/lib.rs")
                .filter(|path| section.auto.lib && snapshot.contains_file(path)),
        };
        packages.push(Package {
            manifest_path,
            dir,
            section,
            workspace,
            lib_file,
        });
    }
    packages
}

fn owning_workspace(
    graph: &mut GraphBuilder,
    workspaces: &[Workspace],
    manifest_path: &str,
    dir: &str,
    section: &PackageSection,
) -> Option<usize> {
    if let Some(explicit) = &section.workspace {
        let root = paths::join(dir, explicit);
        let found = workspaces
            .iter()
            .position(|workspace| Some(&workspace.dir) == root.as_ref());
        if found.is_none() {
            graph.gap(
                manifest_path,
                format!("Cargo workspace root {explicit:?} is missing from the snapshot."),
            );
        }
        return found;
    }
    workspaces
        .iter()
        .enumerate()
        .filter(|(_, workspace)| {
            paths::within(&workspace.dir, dir)
                && (workspace.dir == dir
                    || workspace.members.contains(dir)
                    || !workspace
                        .section
                        .exclude
                        .iter()
                        .filter_map(|pattern| paths::join(&workspace.dir, pattern))
                        .any(|excluded| paths::within(&excluded, dir)))
        })
        .max_by_key(|(_, workspace)| workspace.dir.len())
        .map(|(index, _)| index)
}

#[derive(Default)]
struct DependencyExterns {
    normal: BTreeMap<String, String>,
    dev: BTreeMap<String, String>,
    build: BTreeMap<String, String>,
}

fn package_dependencies(
    graph: &mut GraphBuilder,
    workspaces: &[Workspace],
    by_dir: &BTreeMap<&str, &Package>,
    package: &Package,
) -> DependencyExterns {
    let mut externs = DependencyExterns::default();
    let source = package.id();
    for (kind, spec) in &package.section.dependencies {
        let Some((target, extern_name)) =
            resolve_dependency(graph, workspaces, by_dir, package, spec)
        else {
            continue;
        };
        graph.edge(&source, &target, kind.edge_kind(), EdgePrecision::Confirmed);
        let names = match kind {
            DependencyKind::Normal => &mut externs.normal,
            DependencyKind::Dev => &mut externs.dev,
            DependencyKind::Build => &mut externs.build,
        };
        names.insert(extern_name, target);
    }
    externs
}

fn resolve_dependency(
    graph: &mut GraphBuilder,
    workspaces: &[Workspace],
    by_dir: &BTreeMap<&str, &Package>,
    package: &Package,
    spec: &DependencySpec,
) -> Option<(String, String)> {
    let (effective, base_dir) = if spec.location == DependencyLocation::Workspace {
        let inherited = package
            .workspace
            .and_then(|index| workspaces.get(index))
            .and_then(|workspace| {
                let entry = workspace.section.dependencies.get(&spec.key)?;
                Some((entry, workspace.dir.as_str()))
            });
        let Some(inherited) = inherited else {
            graph.gap(
                &package.manifest_path,
                format!(
                    "Dependency {} inherits from a workspace that does not declare it.",
                    spec.key
                ),
            );
            return None;
        };
        inherited
    } else {
        (spec, package.dir.as_str())
    };
    let renamed = effective.package.is_some();
    match &effective.location {
        DependencyLocation::Path(path) => {
            let Some(target) = paths::join(base_dir, path).and_then(|dir| by_dir.get(dir.as_str()))
            else {
                graph.gap(
                    &package.manifest_path,
                    format!(
                        "Path dependency {} at {path:?} is not a Cargo package in the snapshot.",
                        spec.key
                    ),
                );
                return None;
            };
            let extern_name = if renamed {
                spec.key.replace('-', "_")
            } else {
                target.lib_name()
            };
            Some((target.id(), extern_name))
        }
        DependencyLocation::Registry | DependencyLocation::Workspace => {
            let name = effective.package.as_deref().unwrap_or(&effective.key);
            let target = graph.node(GraphNode::cargo_external(name));
            Some((target, spec.key.replace('-', "_")))
        }
    }
}

fn package_roots(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    package: &Package,
    dependencies: &DependencyExterns,
) -> Vec<CrateRoot> {
    let mut own_lib = BTreeMap::new();
    if package.lib_file.is_some() {
        own_lib.insert(package.lib_name(), package.id());
    }
    let scope = |maps: &[&BTreeMap<String, String>]| -> Externs {
        Arc::new(
            maps.iter()
                .flat_map(|map| map.iter().map(|(key, value)| (key.clone(), value.clone())))
                .collect(),
        )
    };
    let normal = scope(&[&dependencies.normal]);
    let lib_tests = scope(&[&dependencies.normal, &dependencies.dev]);
    let with_lib = scope(&[&dependencies.normal, &own_lib]);
    let with_dev = scope(&[&dependencies.normal, &dependencies.dev, &own_lib]);
    let build = scope(&[&dependencies.build]);
    let package_id = package.id();
    let mut roots = Vec::new();
    for (kind, file) in target_files(snapshot, graph, package) {
        if !snapshot.contains_file(&file) {
            graph.gap(
                &package.manifest_path,
                format!("Cargo target root is missing from the snapshot: {file}"),
            );
            continue;
        }
        let file_id = graph.node(GraphNode::file(&file));
        graph.edge(
            &package_id,
            &file_id,
            EdgeKind::PackageRoot,
            EdgePrecision::Confirmed,
        );
        let (externs, test_externs) = match kind {
            TargetKind::Lib => (&normal, &lib_tests),
            TargetKind::Bin => (&with_lib, &with_dev),
            TargetKind::Test | TargetKind::Bench | TargetKind::Example => (&with_dev, &with_dev),
            TargetKind::BuildScript => (&build, &build),
        };
        roots.push(CrateRoot {
            file,
            package_dir: package.dir.clone(),
            externs: externs.clone(),
            test_externs: test_externs.clone(),
        });
    }
    roots
}

fn target_files(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    package: &Package,
) -> BTreeSet<(TargetKind, String)> {
    let section = &package.section;
    let dir = package.dir.as_str();
    let mut files = BTreeSet::new();
    if let Some(lib) = &package.lib_file {
        files.insert((TargetKind::Lib, lib.clone()));
    }
    match &section.build {
        BuildScript::Auto => {
            if let Some(build) =
                paths::join(dir, "build.rs").filter(|path| snapshot.contains_file(path))
            {
                files.insert((TargetKind::BuildScript, build));
            }
        }
        BuildScript::Path(path) => {
            files.extend(paths::join(dir, path).map(|path| (TargetKind::BuildScript, path)));
        }
        BuildScript::Disabled => {}
    }
    let groups = [
        (TargetKind::Bin, &section.bins, "src/bin", section.auto.bins),
        (
            TargetKind::Test,
            &section.tests,
            "tests",
            section.auto.tests,
        ),
        (
            TargetKind::Bench,
            &section.benches,
            "benches",
            section.auto.benches,
        ),
        (
            TargetKind::Example,
            &section.examples,
            "examples",
            section.auto.examples,
        ),
    ];
    for (kind, explicit, directory, auto) in groups {
        for target in explicit {
            match explicit_target_file(snapshot, package, kind, directory, target) {
                Some(file) => {
                    files.insert((kind, file));
                }
                None => graph.gap(
                    &package.manifest_path,
                    format!(
                        "Cargo target {} has no path and no conventional source file.",
                        target.name.as_deref().unwrap_or("<unnamed>")
                    ),
                ),
            }
        }
        if auto {
            files.extend(
                discovered_targets(snapshot, dir, kind, directory)
                    .into_iter()
                    .map(|file| (kind, file)),
            );
        }
    }
    files
}

fn explicit_target_file(
    snapshot: &Snapshot,
    package: &Package,
    kind: TargetKind,
    directory: &str,
    target: &TargetSpec,
) -> Option<String> {
    let dir = package.dir.as_str();
    if let Some(path) = &target.path {
        return paths::join(dir, path);
    }
    let name = target.name.as_deref()?;
    let mut candidates = vec![
        format!("{directory}/{name}.rs"),
        format!("{directory}/{name}/main.rs"),
    ];
    if kind == TargetKind::Bin && name == package.section.name {
        candidates.insert(0, "src/main.rs".to_owned());
    }
    candidates
        .iter()
        .filter_map(|candidate| paths::join(dir, candidate))
        .find(|path| snapshot.contains_file(path))
}

fn discovered_targets(
    snapshot: &Snapshot,
    package_dir: &str,
    kind: TargetKind,
    directory: &str,
) -> Vec<String> {
    let mut files = Vec::new();
    if kind == TargetKind::Bin {
        files.extend(
            paths::join(package_dir, "src/main.rs").filter(|path| snapshot.contains_file(path)),
        );
    }
    let Some(directory) = paths::join(package_dir, directory) else {
        return files;
    };
    files.extend(
        snapshot
            .files_in(&directory)
            .filter(|path| path.ends_with(".rs"))
            .map(str::to_owned),
    );
    files.extend(
        snapshot
            .subdirectories(&directory)
            .filter_map(|child| paths::join(child, "main.rs"))
            .filter(|path| snapshot.contains_file(path)),
    );
    files
}

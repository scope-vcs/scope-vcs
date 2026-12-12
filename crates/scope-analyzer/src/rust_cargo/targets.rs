use super::{
    cargo_manifest::{BuildScript, TargetSpec},
    packages::Package,
};
use crate::{model::GraphBuilder, paths, snapshot::Snapshot};
use scope_domain::dependency_graph::{DependencyRoot, DependencyRootKind};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum TargetKind {
    Lib,
    Bin,
    Test,
    Bench,
    Example,
    BuildScript,
}

impl TargetKind {
    fn label(self) -> &'static str {
        match self {
            Self::Lib => "lib",
            Self::Bin => "bin",
            Self::Test => "test",
            Self::Bench => "bench",
            Self::Example => "example",
            Self::BuildScript => "build",
        }
    }

    fn root_kind(self) -> DependencyRootKind {
        match self {
            Self::Lib | Self::Bin | Self::BuildScript => DependencyRootKind::PackageEntry,
            Self::Test | Self::Bench | Self::Example => DependencyRootKind::Test,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Target {
    pub(crate) kind: TargetKind,
    pub(crate) file: String,
    name: Option<String>,
}

impl Target {
    pub(crate) fn root(&self, manifest_path: &str) -> DependencyRoot {
        let source = match &self.name {
            Some(name) => format!("{manifest_path}#{}:{name}", self.kind.label()),
            None => format!("{manifest_path}#{}", self.kind.label()),
        };
        DependencyRoot::new(self.file.as_str(), self.kind.root_kind(), source)
    }
}

pub(crate) fn target_files(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    package: &Package,
) -> BTreeSet<Target> {
    let section = &package.section;
    let dir = package.dir.as_str();
    let mut files = BTreeSet::new();
    let unnamed = |kind, file| Target {
        kind,
        file,
        name: None,
    };
    if let Some(lib) = &package.lib_file {
        files.insert(unnamed(TargetKind::Lib, lib.clone()));
    }
    match &section.build {
        BuildScript::Auto => {
            if let Some(build) =
                paths::join(dir, "build.rs").filter(|path| snapshot.contains_file(path))
            {
                files.insert(unnamed(TargetKind::BuildScript, build));
            }
        }
        BuildScript::Path(path) => {
            files.extend(paths::join(dir, path).map(|path| unnamed(TargetKind::BuildScript, path)));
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
        let mut declared = Vec::new();
        for target in explicit {
            match explicit_target_file(snapshot, package, kind, directory, target) {
                Some(file) => declared.push(Target {
                    kind,
                    name: Some(
                        target
                            .name
                            .clone()
                            .unwrap_or_else(|| implicit_name(&file).to_owned()),
                    ),
                    file,
                }),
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
            let discovered = discovered_targets(snapshot, package, kind, directory)
                .into_iter()
                .filter(|candidate| {
                    !declared.iter().any(|target| {
                        target.name == candidate.name || target.file == candidate.file
                    })
                })
                .collect::<Vec<_>>();
            files.extend(discovered);
        }
        files.extend(declared);
    }
    files
}

fn implicit_name(file: &str) -> &str {
    let name = paths::file_name(file);
    match name.strip_suffix(".rs") {
        Some("main") => paths::file_name(paths::parent_directory(file)),
        Some(stem) => stem,
        None => name,
    }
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
    package: &Package,
    kind: TargetKind,
    directory: &str,
) -> Vec<Target> {
    let package_dir = package.dir.as_str();
    let named = |file: String, name: String| Target {
        kind,
        file,
        name: Some(name),
    };
    let mut targets = Vec::new();
    if kind == TargetKind::Bin {
        targets.extend(
            paths::join(package_dir, "src/main.rs")
                .filter(|path| snapshot.contains_file(path))
                .map(|file| named(file, package.section.name.clone())),
        );
    }
    let Some(directory) = paths::join(package_dir, directory) else {
        return targets;
    };
    targets.extend(
        snapshot
            .files_in(&directory)
            .filter(|path| path.ends_with(".rs"))
            .map(|file| named(file.to_owned(), implicit_name(file).to_owned())),
    );
    targets.extend(
        snapshot
            .subdirectories(&directory)
            .filter_map(|child| paths::join(child, "main.rs"))
            .filter(|path| snapshot.contains_file(path))
            .map(|file| {
                let name = implicit_name(&file).to_owned();
                named(file, name)
            }),
    );
    targets
}

use crate::{
    go::{is_ignored, package_key},
    go_source::go_build_ignored,
    paths::{extension, file_name, join, parent_directory},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult,
    },
};
use std::collections::{BTreeMap, BTreeSet};

const TOOLCHAIN_ASSEMBLY_HEADERS: &[&str] = &["textflag.h", "go_asm.h", "funcdata.h", "go_tls.h"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NonGoMember {
    Assembly,
    SystemObject,
    Header,
}

impl NonGoMember {
    fn of(path: &str) -> Option<Self> {
        match extension(path).as_str() {
            "s" => Some(Self::Assembly),
            "syso" => Some(Self::SystemObject),
            "h" => Some(Self::Header),
            _ => None,
        }
    }
}

pub(crate) fn link_go_non_go_members(
    result: &mut AdapterResult,
    files: &[AdapterInputFile],
    tracked_paths: &BTreeSet<String>,
    package_directories: &BTreeSet<String>,
) {
    let contents = files
        .iter()
        .filter_map(|file| Some((file.path.as_str(), file.content.as_deref()?)))
        .collect::<BTreeMap<_, _>>();
    for path in tracked_paths {
        if result.edge_budget_exhausted() {
            return;
        }
        let Some(member) = NonGoMember::of(path) else {
            continue;
        };
        let directory = parent_directory(path);
        if is_ignored(path) || !package_directories.contains(directory) {
            continue;
        }
        let content = contents.get(path.as_str()).copied();
        if member == NonGoMember::Assembly && content.is_some_and(go_build_ignored) {
            continue;
        }
        let package = package_key(directory);
        let owner = (AdapterNodeKind::Package, package.as_str());
        let file = (AdapterNodeKind::File, path.as_str());
        result.node(AdapterNodeKind::Package, &package, AdapterLanguage::Go);
        result.node(AdapterNodeKind::File, path, AdapterLanguage::Go);
        let memberships = match member {
            NonGoMember::Assembly => [Some((owner, file)), Some((file, owner))],
            NonGoMember::SystemObject | NonGoMember::Header => [Some((owner, file)), None],
        };
        for (source, target) in memberships.into_iter().flatten() {
            result.edge(
                source,
                target,
                AdapterEdgeKind::PackageMember,
                AdapterEdgePrecision::Confirmed,
            );
        }
        if member == NonGoMember::Assembly {
            match content {
                Some(content) => link_assembly_includes(result, path, content, tracked_paths),
                None => result.gap(
                    path,
                    "Go assembly content is not materialized; its build constraints and #include directives were not inspected",
                ),
            }
        }
    }
}

fn link_assembly_includes(
    result: &mut AdapterResult,
    source: &str,
    content: &str,
    tracked_paths: &BTreeSet<String>,
) {
    let directory = parent_directory(source);
    for header in assembly_includes(content) {
        let target = join(directory, header).filter(|target| tracked_paths.contains(target));
        match target {
            Some(target) => {
                result.node(AdapterNodeKind::File, &target, AdapterLanguage::Go);
                result.edge(
                    (AdapterNodeKind::File, source),
                    (AdapterNodeKind::File, &target),
                    AdapterEdgeKind::Include,
                    AdapterEdgePrecision::Confirmed,
                );
            }
            None if file_name(header) == header && TOOLCHAIN_ASSEMBLY_HEADERS.contains(&header) => {
            }
            None => result.gap(source, format!("unresolved Go assembly #include: {header}")),
        }
    }
}

fn assembly_includes(content: &str) -> Vec<&str> {
    content
        .lines()
        .filter_map(|line| {
            let directive = line.trim_start().strip_prefix('#')?.trim_start();
            let operand = directive.strip_prefix("include")?.trim();
            let (open, close) = match operand.chars().next()? {
                '"' => ('"', '"'),
                '<' => ('<', '>'),
                _ => return None,
            };
            let operand = operand.strip_prefix(open)?;
            operand.find(close).map(|end| &operand[..end])
        })
        .collect()
}

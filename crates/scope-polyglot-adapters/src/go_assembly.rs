use crate::{
    go::{is_ignored, package_key},
    go_source::go_build_ignored,
    paths::{extension, file_name, join, parent_directory},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult,
    },
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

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
                Some(content) => {
                    link_assembly_includes(result, path, content, tracked_paths, &contents)
                }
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
    assembly: &str,
    content: &str,
    tracked_paths: &BTreeSet<String>,
    contents: &BTreeMap<&str, &str>,
) {
    let package_directory = parent_directory(assembly);
    let mut visited = HashSet::from([assembly.to_owned()]);
    let mut pending = vec![(assembly.to_owned(), content)];
    while let Some((source, content)) = pending.pop() {
        for header in assembly_includes(content) {
            let header = header.as_str();
            if result.edge_budget_exhausted() {
                return;
            }
            let target =
                join(package_directory, header).filter(|target| tracked_paths.contains(target));
            let Some(target) = target else {
                if file_name(header) != header || !TOOLCHAIN_ASSEMBLY_HEADERS.contains(&header) {
                    result.gap(
                        &source,
                        format!("unresolved Go assembly #include: {header}"),
                    );
                }
                continue;
            };
            result.node(AdapterNodeKind::File, &target, AdapterLanguage::Go);
            result.edge(
                (AdapterNodeKind::File, &source),
                (AdapterNodeKind::File, &target),
                AdapterEdgeKind::Include,
                AdapterEdgePrecision::Confirmed,
            );
            if !visited.insert(target.clone()) {
                continue;
            }
            match contents.get(target.as_str()) {
                Some(content) => pending.push((target, *content)),
                None => result.gap(
                    &target,
                    "Go assembly header content is not materialized; its transitive #include directives were not inspected",
                ),
            }
        }
    }
}

fn assembly_includes(content: &str) -> Vec<String> {
    without_comments(content)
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
            operand.find(close).map(|end| operand[..end].to_owned())
        })
        .collect()
}

fn without_comments(content: &str) -> String {
    let mut stripped = String::with_capacity(content.len());
    let mut characters = content.chars().peekable();
    let mut quote = None;
    while let Some(character) = characters.next() {
        if let Some(open) = quote {
            stripped.push(character);
            if character == '\\' {
                stripped.extend(characters.next_if(|next| *next != '\n'));
            } else if character == open || character == '\n' {
                quote = None;
            }
            continue;
        }
        match (character, characters.peek()) {
            ('/', Some('/')) => while characters.next_if(|next| *next != '\n').is_some() {},
            ('/', Some('*')) => {
                characters.next();
                stripped.push(' ');
                let mut previous = None;
                for inner in characters.by_ref() {
                    if inner == '\n' {
                        stripped.push('\n');
                    }
                    if previous == Some('*') && inner == '/' {
                        break;
                    }
                    previous = Some(inner);
                }
            }
            ('"' | '\'', _) => {
                quote = Some(character);
                stripped.push(character);
            }
            _ => stripped.push(character),
        }
    }
    stripped
}

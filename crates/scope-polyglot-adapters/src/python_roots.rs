use crate::{
    paths::{depth, file_name, join, parent_directory},
    types::AdapterInputFile,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct PythonProject {
    pub(crate) directory: String,
    pub(crate) roots: Vec<String>,
}

pub(crate) fn python_projects(
    files: &[AdapterInputFile],
    package_directories: &BTreeSet<String>,
) -> Vec<PythonProject> {
    let mut projects = BTreeMap::<String, BTreeSet<String>>::new();
    for file in files {
        let name = file_name(&file.path);
        let Some(content) = file.content.as_deref() else {
            continue;
        };
        let configured = match name {
            "pyproject.toml" => pyproject_roots(content),
            "setup.cfg" => setup_cfg_roots(content),
            _ => continue,
        };
        let project = parent_directory(&file.path);
        let roots = projects.entry(project.to_owned()).or_default();
        roots.insert(project.to_owned());
        if let Some(src) = join(project, "src")
            && package_directories.contains(&src)
        {
            roots.insert(src);
        }
        roots.extend(
            configured
                .iter()
                .filter_map(|relative| join(project, relative)),
        );
    }
    let mut projects = projects
        .into_iter()
        .map(|(directory, roots)| PythonProject {
            directory,
            roots: deepest_first(roots.into_iter().collect()),
        })
        .collect::<Vec<_>>();
    projects.sort_by(|left, right| {
        depth(&right.directory)
            .cmp(&depth(&left.directory))
            .then_with(|| left.directory.cmp(&right.directory))
    });
    projects
}

fn deepest_first(mut roots: Vec<String>) -> Vec<String> {
    roots.sort_by(|left, right| depth(right).cmp(&depth(left)).then(left.cmp(right)));
    roots
}

fn pyproject_roots(content: &str) -> Vec<String> {
    let mut roots = Vec::new();
    for (key, value) in toml_assignments(content) {
        let strings = quoted_strings(&value);
        match key.as_str() {
            "tool.setuptools.packages.find.where" | "tool.pytest.ini_options.pythonpath" => {
                roots.extend(strings);
            }
            "tool.setuptools.package-dir" => {
                roots.extend(
                    strings
                        .windows(2)
                        .filter(|pair| pair[0].is_empty())
                        .map(|pair| pair[1].clone()),
                );
            }
            "tool.setuptools.package-dir." | "tool.poetry.packages.from" => {
                roots.extend(strings.into_iter().take(1));
            }
            "tool.poetry.packages" => roots.extend(assigned_strings(&value, "from")),
            "tool.hatch.build.targets.wheel.packages" => roots.extend(
                strings
                    .iter()
                    .map(|package| parent_directory(package.trim_end_matches('/')).to_owned()),
            ),
            _ => {}
        }
    }
    roots
}

fn toml_assignments(content: &str) -> Vec<(String, String)> {
    let mut assignments = Vec::new();
    let mut table = String::new();
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        let line = strip_toml_comment(line).trim();
        if line.starts_with('[') {
            table = line
                .trim_matches(|character| character == '[' || character == ']')
                .split('.')
                .map(|segment| segment.trim().trim_matches(['"', '\'']))
                .collect::<Vec<_>>()
                .join(".");
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key
            .split('.')
            .map(|segment| segment.trim().trim_matches(['"', '\'']))
            .collect::<Vec<_>>()
            .join(".");
        let mut value = value.trim().to_owned();
        while nesting(&value) > 0 {
            let Some(next) = lines.next() else {
                break;
            };
            value.push(' ');
            value.push_str(strip_toml_comment(next).trim());
        }
        let full_key = if table.is_empty() {
            key
        } else {
            format!("{table}.{key}")
        };
        assignments.push((full_key, value));
    }
    assignments
}

fn strip_toml_comment(line: &str) -> &str {
    let mut quote = None;
    for (index, character) in line.char_indices() {
        match (quote, character) {
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), _) if open == character => quote = None,
            (None, '#') => return &line[..index],
            (Some(_) | None, _) => {}
        }
    }
    line
}

fn nesting(value: &str) -> isize {
    let mut quote = None;
    let mut level = 0_isize;
    for character in value.chars() {
        match (quote, character) {
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), _) if open == character => quote = None,
            (None, '[' | '{') => level += 1,
            (None, ']' | '}') => level -= 1,
            (Some(_) | None, _) => {}
        }
    }
    level
}

fn quoted_strings(value: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find(['"', '\'']) {
        let quote = &rest[start..=start];
        let after = &rest[start + 1..];
        let Some(length) = after.find(quote) else {
            break;
        };
        strings.push(after[..length].to_owned());
        rest = &after[length + 1..];
    }
    strings
}

fn assigned_strings(value: &str, key: &str) -> Vec<String> {
    value
        .match_indices(key)
        .filter(|(index, _)| {
            value[..*index]
                .chars()
                .next_back()
                .is_none_or(|character| !character.is_alphanumeric() && character != '_')
        })
        .filter_map(|(index, _)| {
            let rest = value[index + key.len()..].trim_start().strip_prefix('=')?;
            quoted_strings(rest).into_iter().next()
        })
        .collect()
}

fn setup_cfg_roots(content: &str) -> Vec<String> {
    let mut roots = Vec::new();
    let mut section = String::new();
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        if trimmed.starts_with('[') {
            section = trimmed.trim_matches(['[', ']']).trim().to_owned();
            continue;
        }
        let continuation = line.starts_with([' ', '\t']);
        if continuation && let Some(last) = entries.last_mut() {
            last.2.push('\n');
            last.2.push_str(trimmed);
            continue;
        }
        if let Some((key, value)) = trimmed.split_once(['=', ':']) {
            entries.push((
                section.clone(),
                key.trim().to_owned(),
                value.trim().to_owned(),
            ));
        }
    }
    for (section, key, value) in entries {
        match (section.as_str(), key.as_str()) {
            ("options", "package_dir") => roots.extend(value.lines().filter_map(|entry| {
                let (package, directory) = entry.split_once('=')?;
                package
                    .trim()
                    .is_empty()
                    .then(|| directory.trim().to_owned())
            })),
            ("options.packages.find", "where") => roots.push(value.trim().to_owned()),
            _ => {}
        }
    }
    roots
}

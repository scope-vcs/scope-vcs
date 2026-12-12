use super::{
    paths::{depth, file_name, is_within, join_normalized, parent_directory},
    text::without_bom,
    types::AdapterInputFile,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct PythonProject {
    pub(crate) directory: String,
    pub(crate) roots: Vec<String>,
    pub(crate) pytest_roots: Vec<String>,
}

impl PythonProject {
    pub(crate) fn import_roots(&self, source: &str) -> Vec<&str> {
        let roots = self.roots.iter().map(String::as_str);
        if !self.runs_under_pytest(source) {
            return roots.collect();
        }
        let mut selected = Vec::new();
        for root in self.pytest_roots.iter().map(String::as_str).chain(roots) {
            if !selected.contains(&root) {
                selected.push(root);
            }
        }
        selected
    }

    fn runs_under_pytest(&self, source: &str) -> bool {
        let name = file_name(source);
        let directory = parent_directory(source);
        name == "conftest.py"
            || (name.starts_with("test_") && name.ends_with(".py"))
            || name.ends_with("_test.py")
            || directory.split('/').any(|segment| segment == "tests")
            || self
                .pytest_roots
                .iter()
                .filter(|root| !self.roots.contains(root))
                .any(|root| is_within(root, directory))
    }
}

#[derive(Default)]
struct ConfiguredRoots {
    roots: Vec<String>,
    pytest_roots: Vec<String>,
}

pub(crate) fn python_projects(
    files: &[AdapterInputFile],
    package_directories: &BTreeSet<String>,
) -> Vec<PythonProject> {
    let mut projects = BTreeMap::<String, ConfiguredRoots>::new();
    for file in files {
        let name = file_name(&file.path);
        let Some(content) = file.content.as_deref() else {
            continue;
        };
        let content = without_bom(content);
        let configured = match name {
            "pyproject.toml" => pyproject_roots(content),
            "setup.cfg" => ConfiguredRoots {
                roots: setup_cfg_roots(content),
                pytest_roots: Vec::new(),
            },
            _ => continue,
        };
        let project = parent_directory(&file.path);
        let roots = projects.entry(project.to_owned()).or_default();
        let within = |relative: &String| join_normalized(project, relative);
        roots
            .roots
            .extend(configured.roots.iter().filter_map(within));
        roots
            .pytest_roots
            .extend(configured.pytest_roots.iter().filter_map(within));
    }
    let mut projects = projects
        .into_iter()
        .map(|(directory, configured)| {
            let src =
                join_normalized(&directory, "src").filter(|src| package_directories.contains(src));
            let mut roots = Vec::new();
            for root in configured
                .roots
                .into_iter()
                .chain(src)
                .chain([directory.clone()])
            {
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
            PythonProject {
                directory,
                roots,
                pytest_roots: configured.pytest_roots,
            }
        })
        .collect::<Vec<_>>();
    projects.sort_by(|left, right| {
        depth(&right.directory)
            .cmp(&depth(&left.directory))
            .then_with(|| left.directory.cmp(&right.directory))
    });
    projects
}

#[derive(Clone, Copy)]
enum RootSetting {
    Paths,
    PytestPaths,
    PackageDirMap,
    FirstPath,
    PoetryPackages,
    HatchPackages,
}

impl RootSetting {
    fn of(key: &str) -> Option<Self> {
        match key {
            "tool.setuptools.packages.find.where" => Some(Self::Paths),
            "tool.pytest.ini_options.pythonpath" => Some(Self::PytestPaths),
            "tool.setuptools.package-dir" => Some(Self::PackageDirMap),
            "tool.setuptools.package-dir." | "tool.poetry.packages.from" => Some(Self::FirstPath),
            "tool.poetry.packages" => Some(Self::PoetryPackages),
            "tool.hatch.build.targets.wheel.packages" => Some(Self::HatchPackages),
            _ => None,
        }
    }
}

fn pyproject_roots(content: &str) -> ConfiguredRoots {
    let mut configured = ConfiguredRoots::default();
    let roots = &mut configured.roots;
    for (setting, value) in toml_assignments(content, RootSetting::of) {
        let strings = quoted_strings(&value);
        match setting {
            RootSetting::Paths => roots.extend(strings),
            RootSetting::PytestPaths => configured.pytest_roots.extend(strings),
            RootSetting::PackageDirMap => roots.extend(
                strings
                    .windows(2)
                    .filter(|pair| pair[0].is_empty())
                    .map(|pair| pair[1].clone()),
            ),
            RootSetting::FirstPath => roots.extend(strings.into_iter().take(1)),
            RootSetting::PoetryPackages => roots.extend(assigned_strings(&value, "from")),
            RootSetting::HatchPackages => roots.extend(
                strings
                    .iter()
                    .map(|package| parent_directory(package.trim_end_matches('/')).to_owned()),
            ),
        }
    }
    configured
}

fn toml_assignments<T>(content: &str, select: impl Fn(&str) -> Option<T>) -> Vec<(T, String)> {
    let mut assignments = Vec::new();
    let mut table = String::new();
    let mut lines = content.lines();
    while let Some(raw) = lines.next() {
        let mut nesting = TomlNesting::default();
        let line = nesting.advance(raw).trim();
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
        let full_key = if table.is_empty() {
            key
        } else {
            format!("{table}.{key}")
        };
        let selected = select(&full_key);
        let mut value = match selected {
            Some(_) => value.trim().to_owned(),
            None => String::new(),
        };
        while nesting.is_open() {
            let Some(next) = lines.next() else {
                break;
            };
            let next = nesting.advance(next).trim();
            if selected.is_some() {
                value.push(' ');
                value.push_str(next);
            }
        }
        if let Some(selected) = selected {
            assignments.push((selected, value));
        }
    }
    assignments
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TomlString {
    Basic,
    Literal,
    MultilineBasic,
    MultilineLiteral,
}

impl TomlString {
    fn quote(self) -> u8 {
        match self {
            Self::Basic | Self::MultilineBasic => b'"',
            Self::Literal | Self::MultilineLiteral => b'\'',
        }
    }

    fn escapes(self) -> bool {
        matches!(self, Self::Basic | Self::MultilineBasic)
    }

    fn multiline(self) -> bool {
        matches!(self, Self::MultilineBasic | Self::MultilineLiteral)
    }
}

#[derive(Default)]
struct TomlNesting {
    depth: usize,
    string: Option<TomlString>,
}

impl TomlNesting {
    fn is_open(&self) -> bool {
        self.depth > 0 || self.string.is_some_and(TomlString::multiline)
    }

    fn advance<'l>(&mut self, line: &'l str) -> &'l str {
        let bytes = line.as_bytes();
        let quote_run = |from: usize, quote: u8| {
            bytes[from..]
                .iter()
                .take_while(|byte| **byte == quote)
                .count()
        };
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            match self.string {
                Some(string) if string.escapes() && byte == b'\\' => index += 1,
                Some(string) if byte == string.quote() => {
                    if !string.multiline() {
                        self.string = None;
                    } else {
                        let run = quote_run(index, byte);
                        if run >= 3 {
                            self.string = None;
                        }
                        index += run - 1;
                    }
                }
                Some(_) => {}
                None => match byte {
                    b'#' => return &line[..index],
                    b'"' | b'\'' => {
                        let multiline = quote_run(index, byte) >= 3;
                        self.string = Some(match (byte, multiline) {
                            (b'"', false) => TomlString::Basic,
                            (b'"', true) => TomlString::MultilineBasic,
                            (_, false) => TomlString::Literal,
                            (_, true) => TomlString::MultilineLiteral,
                        });
                        if multiline {
                            index += 2;
                        }
                    }
                    b'[' | b'{' => self.depth += 1,
                    b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                    _ => {}
                },
            }
            index += 1;
        }
        if self.string.is_some_and(|string| !string.multiline()) {
            self.string = None;
        }
        line
    }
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

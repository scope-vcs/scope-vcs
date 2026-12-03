use crate::{
    go_replace::{GoReplaceTarget, GoReplacement},
    paths::join,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoModule {
    pub(crate) directory: String,
    pub(crate) path: String,
    pub(crate) go_version: Option<(u32, u32)>,
    pub(crate) requirements: BTreeMap<String, String>,
    pub(crate) replacements: Vec<GoReplacement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoWorkspace {
    pub(crate) directory: String,
    pub(crate) modules: BTreeSet<String>,
    pub(crate) replacements: Vec<GoReplacement>,
}

impl GoModule {
    pub(crate) fn vendors_by_default(&self) -> bool {
        self.go_version >= Some((1, 14))
    }
}

pub(crate) fn parse_go_mod(directory: &str, content: &str) -> Result<GoModule, String> {
    let mut path = None;
    let mut go_version = None;
    let mut requirements = BTreeMap::new();
    let mut replacements = Vec::new();
    for (keyword, specification) in directives(content, &["module", "go", "require", "replace"]) {
        match keyword {
            "module" => path = specification.split_whitespace().next().map(unquote),
            "go" => go_version = parse_go_version(specification),
            "require" => requirements.extend(parse_require(specification)),
            _ => replacements.extend(parse_replace(directory, specification)),
        }
    }
    let path = path.ok_or_else(|| "go.mod has no module directive".to_owned())?;
    Ok(GoModule {
        directory: directory.to_owned(),
        path: path.to_owned(),
        go_version,
        requirements,
        replacements,
    })
}

pub(crate) fn parse_go_work(directory: &str, content: &str) -> GoWorkspace {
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

fn parse_go_version(specification: &str) -> Option<(u32, u32)> {
    let mut parts = specification.split_whitespace().next()?.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts
        .next()?
        .split(|character: char| !character.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((major, minor))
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

use super::{
    go_replace::{GoReplaceTarget, GoReplacement},
    go_source::decode_go_interpreted_string,
    paths::join_normalized,
    text::without_bom,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    iter::Peekable,
    str::Chars,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoModule {
    pub(crate) directory: String,
    pub(crate) path: String,
    pub(crate) go_version: Option<(u32, u32)>,
    pub(crate) requirements: BTreeMap<String, String>,
    pub(crate) replacements: Vec<GoReplacement>,
    pub(crate) exclusions: BTreeSet<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoWorkspace {
    pub(crate) directory: String,
    pub(crate) go_version: Option<(u32, u32)>,
    pub(crate) modules: BTreeSet<String>,
    pub(crate) replacements: Vec<GoReplacement>,
}

impl GoModule {
    pub(crate) fn vendors_by_default(&self) -> bool {
        self.go_version >= Some((1, 14))
    }
}

pub(crate) fn imports_only_listed_vendor_packages(go_version: Option<(u32, u32)>) -> bool {
    go_version >= Some((1, 23))
}

pub(crate) fn parse_go_mod(directory: &str, content: &str) -> Result<GoModule, String> {
    let mut path = None;
    let mut go_version = None;
    let mut requirements = BTreeMap::new();
    let mut replacements = Vec::new();
    let mut exclusions = BTreeSet::new();
    let keywords = ["module", "go", "require", "exclude", "replace"];
    for (keyword, fields) in directives(content, &keywords) {
        match keyword {
            "module" => path = fields.into_iter().next(),
            "go" => go_version = fields.first().and_then(|version| parse_go_version(version)),
            "require" => requirements.extend(parse_require(fields)),
            "exclude" => exclusions.extend(parse_require(fields)),
            _ => replacements.extend(parse_replace(directory, &fields)),
        }
    }
    let path = path.ok_or_else(|| "go.mod has no module directive".to_owned())?;
    Ok(GoModule {
        directory: directory.to_owned(),
        path,
        go_version,
        requirements,
        replacements,
        exclusions,
    })
}

pub(crate) fn parse_go_work(directory: &str, content: &str) -> GoWorkspace {
    let mut go_version = None;
    let mut modules = BTreeSet::new();
    let mut replacements = Vec::new();
    for (keyword, fields) in directives(content, &["go", "use", "replace"]) {
        match keyword {
            "go" => go_version = fields.first().and_then(|version| parse_go_version(version)),
            "use" => modules.extend(
                fields
                    .first()
                    .filter(|path| !path.starts_with('/'))
                    .and_then(|path| join_normalized(directory, path)),
            ),
            _ => replacements.extend(parse_replace(directory, &fields)),
        }
    }
    GoWorkspace {
        directory: directory.to_owned(),
        go_version,
        modules,
        replacements,
    }
}

fn directives(content: &str, keywords: &[&'static str]) -> Vec<(&'static str, Vec<String>)> {
    let mut found = Vec::new();
    let mut block = None;
    for line in without_bom(content).lines() {
        let fields = manifest_fields(line);
        if fields.is_empty() {
            continue;
        }
        match block {
            Some(_) if fields == [")"] => block = None,
            Some(keyword) => found.push((keyword, fields)),
            None => {
                let Some(&keyword) = keywords.iter().find(|&&keyword| fields[0] == keyword) else {
                    continue;
                };
                let rest = fields[1..].to_vec();
                if rest == ["("] && keyword != "module" {
                    block = Some(keyword);
                } else {
                    found.push((keyword, rest));
                }
            }
        }
    }
    found
}

fn manifest_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut characters = line.chars().peekable();
    while let Some(&character) = characters.peek() {
        if starts_with(&characters, "//") {
            break;
        }
        if starts_with(&characters, "=>") {
            characters.nth(1);
            fields.push("=>".to_owned());
            continue;
        }
        characters.next();
        match character {
            ' ' | '\t' | '\r' => {}
            '"' | '`' => fields.push(quoted(&mut characters, character)),
            '(' | ')' => fields.push(character.to_string()),
            _ => fields.push(bare(&mut characters, character)),
        }
    }
    fields
}

fn starts_with(characters: &Peekable<Chars<'_>>, prefix: &str) -> bool {
    characters.clone().take(prefix.len()).eq(prefix.chars())
}

fn quoted(characters: &mut Peekable<Chars<'_>>, delimiter: char) -> String {
    let mut value = String::new();
    while let Some(character) = characters.next() {
        match character {
            _ if character == delimiter => break,
            '\\' if delimiter == '"' => {
                value.push(character);
                value.extend(characters.next());
            }
            _ => value.push(character),
        }
    }
    if delimiter == '"' {
        decode_go_interpreted_string(&value).unwrap_or(value)
    } else {
        value
    }
}

fn bare(characters: &mut Peekable<Chars<'_>>, first: char) -> String {
    let mut value = first.to_string();
    while !starts_with(characters, "//") && !starts_with(characters, "=>") {
        let Some(character) = characters
            .next_if(|character| !matches!(character, ' ' | '\t' | '\r' | '"' | '`' | '(' | ')'))
        else {
            break;
        };
        value.push(character);
    }
    value
}

fn parse_go_version(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts
        .next()?
        .split(|character: char| !character.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((major, minor))
}

fn parse_require(fields: Vec<String>) -> Option<(String, String)> {
    let mut fields = fields.into_iter();
    Some((fields.next()?, fields.next()?))
}

pub(crate) fn parse_replace(directory: &str, fields: &[String]) -> Option<GoReplacement> {
    let arrow = fields.iter().position(|field| field == "=>")?;
    let (old, new) = (&fields[..arrow], &fields[arrow + 1..]);
    let module = old.first()?;
    let version = old.get(1).cloned();
    let path = new.first()?;
    let local = path == "." || path == ".." || path.starts_with("./") || path.starts_with("../");
    let target = if local {
        GoReplaceTarget::Local(join_normalized(directory, path)?)
    } else {
        GoReplaceTarget::Remote(new.join(" "))
    };
    Some(GoReplacement {
        module: module.clone(),
        version,
        target,
    })
}

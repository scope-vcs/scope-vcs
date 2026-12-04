use crate::{
    go_source::{decode_go_interpreted_string, go_line_start_comments},
    paths::parent_directory,
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterLanguage, AdapterNodeKind, AdapterResult,
    },
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
enum GlobToken {
    Literal(char),
    AnyCharacter,
    AnySequence,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

pub(crate) fn link_go_embeds(
    result: &mut AdapterResult,
    source: &str,
    content: &str,
    tracked_paths: &BTreeSet<String>,
) {
    let directory = parent_directory(source);
    for pattern in embed_patterns(content) {
        if result.edge_budget_exhausted() {
            return;
        }
        let pattern = match pattern {
            Ok(pattern) => pattern,
            Err(directive) => {
                result.gap(source, format!("malformed Go embed directive: {directive}"));
                continue;
            }
        };
        let Some(embedded) = embedded_files(directory, &pattern, tracked_paths) else {
            result.gap(source, format!("invalid Go embed pattern: {pattern}"));
            continue;
        };
        if embedded.is_empty() {
            result.gap(
                source,
                format!("Go embed pattern matches no tracked file: {pattern}"),
            );
        }
        for path in embedded {
            if result.edge_budget_exhausted() {
                return;
            }
            result.node(AdapterNodeKind::File, path, AdapterLanguage::Go);
            result.edge(
                (AdapterNodeKind::File, source),
                (AdapterNodeKind::File, path),
                AdapterEdgeKind::Include,
                AdapterEdgePrecision::Confirmed,
            );
        }
    }
}

fn embed_patterns(content: &str) -> Vec<Result<String, &str>> {
    go_line_start_comments(content)
        .into_iter()
        .filter_map(|comment| {
            let arguments = comment.strip_prefix("//go:embed")?;
            (arguments.is_empty() || arguments.starts_with([' ', '\t']))
                .then(|| directive_arguments(arguments).ok_or(comment))
        })
        .flat_map(|parsed| match parsed {
            Ok(patterns) => patterns.into_iter().map(Ok).collect::<Vec<_>>(),
            Err(directive) => vec![Err(directive)],
        })
        .collect()
}

fn directive_arguments(arguments: &str) -> Option<Vec<String>> {
    let mut patterns = Vec::new();
    let mut rest = arguments.trim_start();
    while let Some(first) = rest.chars().next() {
        let (pattern, remainder) = match first {
            '`' => {
                let end = rest[1..].find('`')? + 1;
                (rest[1..end].to_owned(), &rest[end + 1..])
            }
            '"' => double_quoted(&rest[1..])?,
            _ => {
                let end = rest.find([' ', '\t']).unwrap_or(rest.len());
                (rest[..end].to_owned(), &rest[end..])
            }
        };
        if !remainder.is_empty() && !remainder.starts_with([' ', '\t']) {
            return None;
        }
        patterns.push(pattern);
        rest = remainder.trim_start();
    }
    (!patterns.is_empty()).then_some(patterns)
}

fn double_quoted(rest: &str) -> Option<(String, &str)> {
    let mut characters = rest.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => {
                return Some((
                    decode_go_interpreted_string(&rest[..index])?,
                    &rest[index + 1..],
                ));
            }
            '\\' => {
                characters.next()?;
            }
            _ => {}
        }
    }
    None
}

fn embedded_files<'t>(
    directory: &str,
    pattern: &str,
    tracked_paths: &'t BTreeSet<String>,
) -> Option<Vec<&'t str>> {
    let (all, glob) = pattern
        .strip_prefix("all:")
        .map_or((false, pattern), |glob| (true, glob));
    let segments = glob
        .split('/')
        .map(|segment| match segment {
            "" | "." | ".." => None,
            segment => glob_tokens(segment),
        })
        .collect::<Option<Vec<_>>>()?;
    let prefix = if directory.is_empty() {
        String::new()
    } else {
        format!("{directory}/")
    };
    let literal = segments
        .iter()
        .map_while(|tokens| {
            tokens
                .iter()
                .map(|token| match token {
                    GlobToken::Literal(character) => Some(*character),
                    GlobToken::AnyCharacter | GlobToken::AnySequence | GlobToken::Class { .. } => {
                        None
                    }
                })
                .collect::<Option<String>>()
        })
        .collect::<Vec<_>>();
    let matches = |path: &&str| {
        let names = path[prefix.len()..].split('/').collect::<Vec<_>>();
        names.len() >= segments.len()
            && segments
                .iter()
                .zip(&names)
                .all(|(tokens, name)| glob_matches(tokens, &name.chars().collect::<Vec<_>>()))
            && (all
                || names[segments.len()..]
                    .iter()
                    .all(|name| !name.starts_with(['.', '_'])))
            && !in_nested_module(&prefix, &names, tracked_paths)
    };
    let literal_path = format!("{prefix}{}", literal.join("/"));
    if literal.len() == segments.len()
        && let Some(file) = tracked_paths.get(&literal_path)
    {
        return Some(Some(file.as_str()).filter(matches).into_iter().collect());
    }
    let candidates = if literal.is_empty() {
        prefix.clone()
    } else {
        format!("{literal_path}/")
    };
    Some(
        tracked_paths
            .range(candidates.clone()..)
            .take_while(|path| path.starts_with(&candidates))
            .map(String::as_str)
            .filter(matches)
            .collect(),
    )
}

fn in_nested_module(prefix: &str, names: &[&str], tracked_paths: &BTreeSet<String>) -> bool {
    (1..names.len()).any(|depth| {
        tracked_paths.contains(&format!("{prefix}{}/go.mod", names[..depth].join("/")))
    })
}

fn glob_tokens(segment: &str) -> Option<Vec<GlobToken>> {
    let mut tokens = Vec::new();
    let mut characters = segment.chars().peekable();
    while let Some(character) = characters.next() {
        tokens.push(match character {
            '*' => GlobToken::AnySequence,
            '?' => GlobToken::AnyCharacter,
            '\\' => GlobToken::Literal(characters.next()?),
            '[' => {
                let negated = characters.next_if_eq(&'^').is_some();
                let mut ranges = Vec::new();
                loop {
                    if !ranges.is_empty() && characters.next_if_eq(&']').is_some() {
                        break;
                    }
                    let low = class_character(&mut characters)?;
                    let high = if characters.next_if_eq(&'-').is_some() {
                        class_character(&mut characters)?
                    } else {
                        low
                    };
                    if low > high {
                        return None;
                    }
                    ranges.push((low, high));
                }
                GlobToken::Class { negated, ranges }
            }
            literal => GlobToken::Literal(literal),
        });
    }
    Some(tokens)
}

fn class_character(characters: &mut impl Iterator<Item = char>) -> Option<char> {
    match characters.next()? {
        '-' | ']' => None,
        '\\' => characters.next(),
        character => Some(character),
    }
}

fn glob_matches(tokens: &[GlobToken], name: &[char]) -> bool {
    let mut matched = vec![false; name.len() + 1];
    matched[0] = true;
    for token in tokens {
        let mut next = vec![false; name.len() + 1];
        for position in 0..=name.len() {
            next[position] = match token {
                GlobToken::AnySequence => matched[position] || (position > 0 && next[position - 1]),
                GlobToken::Literal(_) | GlobToken::AnyCharacter | GlobToken::Class { .. } => {
                    position > 0
                        && matched[position - 1]
                        && token.matches_character(name[position - 1])
                }
            };
        }
        matched = next;
    }
    matched[name.len()]
}

impl GlobToken {
    fn matches_character(&self, character: char) -> bool {
        match self {
            GlobToken::AnySequence | GlobToken::AnyCharacter => true,
            GlobToken::Literal(literal) => *literal == character,
            GlobToken::Class { negated, ranges } => {
                ranges
                    .iter()
                    .any(|(low, high)| (low..=high).contains(&&character))
                    != *negated
            }
        }
    }
}

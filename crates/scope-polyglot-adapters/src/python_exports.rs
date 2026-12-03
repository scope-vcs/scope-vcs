use crate::{
    python_imports::dotted_name,
    python_lexer::{Token, tokenize},
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PackageAttribute {
    Defined,
    Absent,
    Dynamic,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PackageExports {
    names: BTreeSet<String>,
    dynamic: bool,
}

const COMPOUND_KEYWORDS: &[&str] = &[
    "if", "elif", "else", "for", "while", "try", "except", "finally", "with", "def", "class",
    "async",
];

impl PackageExports {
    pub(crate) fn scan(package: &str, source: &str) -> Self {
        let mut exports = Self::default();
        let tokens = tokenize(source);
        for line in tokens.split(|token| *token == Token::Newline) {
            if line.first() == Some(&Token::Indent) {
                continue;
            }
            for statement in line.split(|token| *token == Token::Semicolon) {
                if exports.compound(statement) {
                    break;
                }
                exports.simple(package, statement);
            }
        }
        exports
    }

    pub(crate) fn attribute(&self, name: &str) -> PackageAttribute {
        if self.names.contains(name) {
            PackageAttribute::Defined
        } else if self.dynamic {
            PackageAttribute::Dynamic
        } else {
            PackageAttribute::Absent
        }
    }

    fn compound(&mut self, statement: &[Token<'_>]) -> bool {
        let header = match statement {
            [Token::Name("async"), rest @ ..] => rest,
            header => header,
        };
        match header {
            [Token::Name("def"), Token::Name("__getattr__"), ..] => self.dynamic = true,
            [Token::Name("def" | "class"), Token::Name(name), ..] => {
                self.names.insert((*name).to_owned());
            }
            _ => {}
        }
        matches!(statement.first(), Some(Token::Name(keyword)) if COMPOUND_KEYWORDS.contains(keyword))
    }

    fn simple(&mut self, package: &str, statement: &[Token<'_>]) {
        match statement {
            [Token::Name("import"), rest @ ..] => self.import(package, rest),
            [Token::Name("from"), rest @ ..] => self.from(package, rest),
            [Token::Name(name), Token::Colon, rest @ ..] => {
                if rest.contains(&Token::Other) {
                    self.names.insert((*name).to_owned());
                }
            }
            _ => self.names.extend(assignment_targets(statement)),
        }
    }

    fn import(&mut self, package: &str, rest: &[Token<'_>]) {
        for part in rest.split(|token| *token == Token::Comma) {
            let (module, used) = dotted_name(part);
            let bound = match &part[used..] {
                [Token::Name("as"), Token::Name(alias)] => *alias,
                _ => module.split('.').next().unwrap_or_default(),
            };
            if !bound.is_empty() && !loads_submodule(0, &module, None, package, bound) {
                self.names.insert(bound.to_owned());
            }
        }
    }

    fn from(&mut self, package: &str, rest: &[Token<'_>]) {
        let level = rest
            .iter()
            .take_while(|token| **token == Token::Dot)
            .count();
        let (module, used) = dotted_name(&rest[level..]);
        let Some((Token::Name("import"), names)) = rest[level + used..].split_first() else {
            return;
        };
        if names.contains(&Token::Star) {
            self.dynamic = true;
            return;
        }
        for part in names.split(|token| *token == Token::Comma) {
            let mut words = part.iter().filter_map(|token| token.name());
            let Some(original) = words.next() else {
                continue;
            };
            let bound = match (words.next(), words.next()) {
                (Some("as"), Some(alias)) => alias,
                _ => original,
            };
            if !loads_submodule(level, &module, Some(original), package, bound) {
                self.names.insert(bound.to_owned());
            }
        }
    }
}

fn loads_submodule(
    level: usize,
    module: &str,
    original: Option<&str>,
    package: &str,
    bound: &str,
) -> bool {
    let segments = module
        .split('.')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    match level {
        0 => {
            segments.windows(2).any(|pair| pair == [package, bound])
                || (segments.last() == Some(&package) && original == Some(bound))
        }
        1 => match segments.first() {
            Some(first) => *first == bound,
            None => original == Some(bound),
        },
        _ => false,
    }
}

fn assignment_targets(statement: &[Token<'_>]) -> Vec<String> {
    let Some(end) = statement.iter().position(|token| *token == Token::Other) else {
        return Vec::new();
    };
    let targets = &statement[..end];
    let simple = targets.windows(2).all(|pair| {
        !matches!(
            pair,
            [Token::Name(_), Token::Name(_) | Token::Open(_)] | [Token::Close, Token::Name(_)]
        )
    }) && targets.iter().all(|token| {
        matches!(
            token,
            Token::Name(_) | Token::Comma | Token::Open(b'(' | b'[') | Token::Close | Token::Star
        )
    });
    if !simple {
        return Vec::new();
    }
    targets
        .iter()
        .filter_map(|token| token.name())
        .map(ToOwned::to_owned)
        .collect()
}

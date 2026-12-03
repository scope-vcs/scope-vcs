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
    uncertain: BTreeSet<String>,
    dynamic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Scope,
    Branch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binding {
    Definite,
    Conditional,
}

const BRANCH_KEYWORDS: &[&str] = &[
    "if", "elif", "else", "for", "while", "try", "except", "finally", "with",
];

const SOFT_BRANCH_KEYWORDS: &[&str] = &["match", "case"];

impl PackageExports {
    pub(crate) fn scan(package: &str, source: &str) -> Self {
        let mut exports = Self::default();
        let tokens = tokenize(source);
        let mut blocks: Vec<(usize, Block)> = Vec::new();
        for line in tokens.split(|token| *token == Token::Newline) {
            let (width, line) = match line {
                [Token::Indent(width), rest @ ..] => (*width, rest),
                line => (0, line),
            };
            if line.is_empty() {
                continue;
            }
            while blocks.last().is_some_and(|(header, _)| *header >= width) {
                blocks.pop();
            }
            let outer = binding_within(&blocks);
            let Some((block, colon)) = compound_header(line) else {
                exports.statements(package, outer, line);
                continue;
            };
            if let Some(binding) = outer {
                exports.header(binding, block, &line[..colon]);
            }
            blocks.push((width, block));
            exports.statements(package, binding_within(&blocks), &line[colon + 1..]);
        }
        exports
    }

    pub(crate) fn attribute(&self, name: &str) -> PackageAttribute {
        if self.names.contains(name) {
            PackageAttribute::Defined
        } else if self.dynamic || self.uncertain.contains(name) {
            PackageAttribute::Dynamic
        } else {
            PackageAttribute::Absent
        }
    }

    fn bind(&mut self, binding: Binding, name: &str) {
        match binding {
            Binding::Definite => {
                self.uncertain.remove(name);
                self.names.insert(name.to_owned());
            }
            Binding::Conditional => {
                if !self.names.contains(name) {
                    self.uncertain.insert(name.to_owned());
                }
            }
        }
    }

    fn unbind(&mut self, binding: Binding, name: &str) {
        let bound = self.names.remove(name);
        match binding {
            Binding::Definite => {
                self.uncertain.remove(name);
            }
            Binding::Conditional => {
                if bound {
                    self.uncertain.insert(name.to_owned());
                }
            }
        }
    }

    fn header(&mut self, binding: Binding, block: Block, header: &[Token<'_>]) {
        let header = match header {
            [Token::Name("async"), rest @ ..] => rest,
            header => header,
        };
        match header {
            [Token::Name("def"), Token::Name("__getattr__"), ..] => self.dynamic = true,
            [Token::Name("def" | "class"), Token::Name(name), ..] => self.bind(binding, name),
            [Token::Name("for"), rest @ ..] => {
                let end = rest
                    .iter()
                    .position(|token| *token == Token::Name("in"))
                    .unwrap_or(rest.len());
                for name in target_names(&rest[..end]) {
                    self.bind(Binding::Conditional, name);
                }
            }
            _ if block == Block::Branch => {
                for pair in header.windows(2) {
                    if let [Token::Name("as"), Token::Name(name)] = pair {
                        self.bind(Binding::Conditional, name);
                    }
                }
            }
            _ => {}
        }
    }

    fn statements(&mut self, package: &str, binding: Option<Binding>, line: &[Token<'_>]) {
        let Some(binding) = binding else {
            return;
        };
        for statement in line.split(|token| *token == Token::Semicolon) {
            self.simple(package, binding, statement);
        }
    }

    fn simple(&mut self, package: &str, binding: Binding, statement: &[Token<'_>]) {
        match statement {
            [Token::Name("import"), rest @ ..] => self.import(package, binding, rest),
            [Token::Name("from"), rest @ ..] => self.from(package, binding, rest),
            [Token::Name("del"), rest @ ..] => {
                for target in rest.split(|token| *token == Token::Comma) {
                    let mut tokens = target
                        .iter()
                        .filter(|token| !matches!(token, Token::Open(_) | Token::Close));
                    if let (Some(Token::Name(name)), None) = (tokens.next(), tokens.next()) {
                        self.unbind(binding, name);
                    }
                }
            }
            [Token::Name(name), Token::Colon, rest @ ..] => {
                if rest.contains(&Token::Other) {
                    self.bind(binding, name);
                }
            }
            _ => {
                for name in assignment_targets(statement) {
                    self.bind(binding, name);
                }
            }
        }
    }

    fn import(&mut self, package: &str, binding: Binding, rest: &[Token<'_>]) {
        for part in rest.split(|token| *token == Token::Comma) {
            let (module, used) = dotted_name(part);
            let bound = match &part[used..] {
                [Token::Name("as"), Token::Name(alias)] => *alias,
                _ => module.split('.').next().unwrap_or_default(),
            };
            if !bound.is_empty() && !loads_submodule(0, &module, None, package, bound) {
                self.bind(binding, bound);
            }
        }
    }

    fn from(&mut self, package: &str, binding: Binding, rest: &[Token<'_>]) {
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
                self.bind(binding, bound);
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

fn binding_within(blocks: &[(usize, Block)]) -> Option<Binding> {
    if blocks.iter().any(|(_, block)| *block == Block::Scope) {
        None
    } else if blocks.is_empty() {
        Some(Binding::Definite)
    } else {
        Some(Binding::Conditional)
    }
}

fn compound_header(line: &[Token<'_>]) -> Option<(Block, usize)> {
    let header = match line {
        [Token::Name("async"), rest @ ..] => rest,
        line => line,
    };
    let block = match header {
        [Token::Name("def" | "class"), ..] => Block::Scope,
        [Token::Name(keyword), ..] if BRANCH_KEYWORDS.contains(keyword) => Block::Branch,
        [Token::Name(keyword), next, ..]
            if SOFT_BRANCH_KEYWORDS.contains(keyword)
                && !matches!(
                    next,
                    Token::Colon | Token::Other | Token::Dot | Token::Comma | Token::Close
                ) =>
        {
            Block::Branch
        }
        _ => return None,
    };
    let mut depth = 0_usize;
    let colon = line.iter().enumerate().position(|(index, token)| {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close {
            depth = depth.saturating_sub(1);
        }
        depth == 0 && *token == Token::Colon && line.get(index + 1) != Some(&Token::Other)
    })?;
    Some((block, colon))
}

fn target_names<'a>(targets: &[Token<'a>]) -> Vec<&'a str> {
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
    targets.iter().filter_map(|token| token.name()).collect()
}

fn assignment_targets<'a>(statement: &[Token<'a>]) -> Vec<&'a str> {
    let Some(end) = statement.iter().position(|token| *token == Token::Other) else {
        return Vec::new();
    };
    target_names(&statement[..end])
}

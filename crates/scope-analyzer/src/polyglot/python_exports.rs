use super::{
    python_expression_locals::walrus_targets,
    python_imports::dotted_name,
    python_lexer::{Token, tokenize},
    python_patterns::CasePattern,
    python_sequences::with_items,
    python_strings::string_value,
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PackageAttribute {
    Defined,
    Absent,
    Dynamic,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum WildcardExports {
    #[default]
    Absent,
    Listed(BTreeSet<String>),
    Dynamic,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PackageExports {
    names: BTreeSet<String>,
    uncertain: BTreeSet<String>,
    dynamic: bool,
    wildcard: WildcardExports,
}

const ALL: Token<'static> = Token::Name("__all__");
const ATTRIBUTE_HOOK: &str = "__getattr__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Block {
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
    pub(crate) fn scan(packages: &[String], source: &str) -> Self {
        let mut exports = Self::default();
        let tokens = tokenize(source);
        let mut blocks: Vec<(usize, Block)> = Vec::new();
        let mut globals = BTreeSet::new();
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
                exports.statements(packages, outer, line, &mut globals);
                continue;
            };
            if let Some(binding) = outer {
                exports.header(binding, block, &line[..colon]);
                exports.walrus(&line[..colon]);
            }
            blocks.push((width, block));
            let body = &line[colon + 1..];
            exports.statements(packages, binding_within(&blocks), body, &mut globals);
        }
        exports.rebound_from_nested_scopes(globals);
        exports
    }

    fn rebound_from_nested_scopes(&mut self, globals: BTreeSet<String>) {
        for name in globals {
            if name == "__all__" {
                self.wildcard = WildcardExports::Dynamic;
            }
            self.names.remove(&name);
            self.uncertain.insert(name);
        }
    }

    pub(crate) fn wildcard(&self) -> &WildcardExports {
        &self.wildcard
    }

    pub(crate) fn attribute(&self, name: &str) -> PackageAttribute {
        if self.names.contains(name) {
            PackageAttribute::Defined
        } else if self.dynamic
            || self.uncertain.contains(name)
            || self.names.contains(ATTRIBUTE_HOOK)
            || self.uncertain.contains(ATTRIBUTE_HOOK)
        {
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
            header if block == Block::Branch => {
                if let Some(pattern) = CasePattern::parse(header) {
                    for name in pattern.captures {
                        self.bind(Binding::Conditional, name);
                    }
                    return;
                }
                if let [Token::Name("with"), items @ ..] = header {
                    for target in with_items(items)
                        .into_iter()
                        .filter_map(|(_, target)| target)
                    {
                        for name in target_names(target) {
                            self.bind(Binding::Conditional, name);
                        }
                    }
                    return;
                }
                let handler = header.first() == Some(&Token::Name("except"));
                for pair in header.windows(2) {
                    if let [Token::Name("as"), Token::Name(name)] = pair {
                        if handler {
                            self.names.remove(*name);
                            self.uncertain.insert((*name).to_owned());
                        } else {
                            self.bind(Binding::Conditional, name);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn statements(
        &mut self,
        packages: &[String],
        binding: Option<Binding>,
        line: &[Token<'_>],
        globals: &mut BTreeSet<String>,
    ) {
        let Some(binding) = binding else {
            if line.contains(&ALL) {
                self.wildcard = WildcardExports::Dynamic;
            }
            for statement in line.split(|token| *token == Token::Semicolon) {
                if let [Token::Name("global"), names @ ..] = statement {
                    globals.extend(
                        names
                            .iter()
                            .filter_map(|token| token.name())
                            .map(str::to_owned),
                    );
                }
            }
            return;
        };
        for statement in line.split(|token| *token == Token::Semicolon) {
            self.walrus(statement);
            self.simple(packages, binding, statement);
        }
    }

    fn walrus(&mut self, tokens: &[Token<'_>]) {
        for (name, _) in walrus_targets(tokens) {
            if name == "__all__" {
                self.wildcard = WildcardExports::Dynamic;
            }
            self.bind(Binding::Conditional, name);
        }
    }

    fn simple(&mut self, packages: &[String], binding: Binding, statement: &[Token<'_>]) {
        if statement.first() != Some(&Token::Name("del")) && statement.contains(&ALL) {
            self.wildcard = std::mem::take(&mut self.wildcard).assigned(binding, statement);
        }
        match statement {
            [Token::Name("import"), rest @ ..] => self.import(packages, binding, rest),
            [Token::Name("from"), rest @ ..] => self.from(packages, binding, rest),
            [Token::Name("del"), rest @ ..] => {
                for target in rest.split(|token| *token == Token::Comma) {
                    let mut tokens = target
                        .iter()
                        .filter(|token| !matches!(token, Token::Open(_) | Token::Close));
                    match (tokens.next(), tokens.next()) {
                        (Some(Token::Name("__all__")), None) => {
                            self.wildcard = match binding {
                                Binding::Definite => WildcardExports::Absent,
                                Binding::Conditional => WildcardExports::Dynamic,
                            };
                        }
                        (Some(Token::Name(name)), None) => self.unbind(binding, name),
                        _ if target.contains(&ALL) => self.wildcard = WildcardExports::Dynamic,
                        _ => {}
                    }
                }
            }
            [Token::Name(name), Token::Colon, rest @ ..] => {
                if top_level_position(rest, Token::Equals).is_some() {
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

    fn import(&mut self, packages: &[String], binding: Binding, rest: &[Token<'_>]) {
        for part in rest.split(|token| *token == Token::Comma) {
            let (module, used) = dotted_name(part);
            let bound = match &part[used..] {
                [Token::Name("as"), Token::Name(alias)] => *alias,
                _ => module.split('.').next().unwrap_or_default(),
            };
            if !bound.is_empty() && !loads_submodule(0, &module, None, packages, bound) {
                self.bind(binding, bound);
            }
        }
    }

    fn from(&mut self, packages: &[String], binding: Binding, rest: &[Token<'_>]) {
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
            if !loads_submodule(level, &module, Some(original), packages, bound) {
                self.bind(binding, bound);
            }
        }
    }
}

impl WildcardExports {
    fn assigned(self, binding: Binding, statement: &[Token<'_>]) -> Self {
        if binding == Binding::Conditional {
            return Self::Dynamic;
        }
        let extension = match statement {
            [ALL, Token::Colon, rest @ ..] => {
                return match top_level_position(rest, Token::Equals) {
                    Some(equals) => {
                        string_list(&rest[equals + 1..]).map_or(Self::Dynamic, Self::Listed)
                    }
                    None => self,
                };
            }
            [ALL, Token::PlusEquals, value @ ..]
            | [
                ALL,
                Token::Dot,
                Token::Name("extend"),
                Token::Open(b'('),
                value @ ..,
                Token::Close,
            ] if matches!(value.first(), Some(Token::Open(b'[' | b'('))) => string_list(value),
            [ALL, Token::Equals, value @ ..] => {
                return string_list(value).map_or(Self::Dynamic, Self::Listed);
            }
            [
                ALL,
                Token::Dot,
                Token::Name("append"),
                Token::Open(b'('),
                value,
                Token::Close,
            ] => string_list(std::slice::from_ref(value)),
            _ => None,
        };
        match (self, extension) {
            (Self::Listed(mut names), Some(extension)) => {
                names.extend(extension);
                Self::Listed(names)
            }
            _ => Self::Dynamic,
        }
    }
}

fn string_list(value: &[Token<'_>]) -> Option<BTreeSet<String>> {
    let items = if let [Token::Open(b'[' | b'('), items @ .., Token::Close] = value {
        items
    } else {
        value
    };
    let mut names = BTreeSet::new();
    let mut parts = items.split(|token| *token == Token::Comma).peekable();
    while let Some(part) = parts.next() {
        match part {
            [] if parts.peek().is_none() => {}
            part => {
                names.insert(string_value(part)?);
            }
        }
    }
    Some(names)
}

fn loads_submodule(
    level: usize,
    module: &str,
    original: Option<&str>,
    packages: &[String],
    bound: &str,
) -> bool {
    match level {
        0 => packages.iter().any(|package| {
            let submodule = format!("{package}.{bound}");
            module == submodule
                || module
                    .strip_prefix(&submodule)
                    .is_some_and(|rest| rest.starts_with('.'))
                || (module == package && original == Some(bound))
        }),
        1 => match module.split('.').find(|segment| !segment.is_empty()) {
            Some(first) => first == bound,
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

pub(crate) fn compound_header(line: &[Token<'_>]) -> Option<(Block, usize)> {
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
                    Token::Colon
                        | Token::Equals
                        | Token::PlusEquals
                        | Token::Walrus
                        | Token::Other
                        | Token::Dot
                        | Token::Comma
                        | Token::Close
                ) =>
        {
            Block::Branch
        }
        _ => return None,
    };
    let colon = top_level_position(line, Token::Colon)?;
    Some((block, colon))
}

pub(crate) fn target_names<'a>(targets: &[Token<'a>]) -> Vec<&'a str> {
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

pub(crate) fn assignment_targets<'a>(statement: &[Token<'a>]) -> Vec<&'a str> {
    let mut names = Vec::new();
    let mut rest = statement;
    while let Some(end) = top_level_position(rest, Token::Equals) {
        names.extend(target_names(&rest[..end]));
        rest = &rest[end + 1..];
    }
    names
}

pub(crate) fn top_level_position(tokens: &[Token<'_>], wanted: Token<'_>) -> Option<usize> {
    let mut depth = 0_usize;
    tokens.iter().position(|token| {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close {
            depth = depth.saturating_sub(1);
        }
        depth == 0 && *token == wanted
    })
}

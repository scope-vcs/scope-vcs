use crate::{
    python_exports::{
        Block, assignment_targets, compound_header, target_names, top_level_position,
    },
    python_expression_locals::walrus_targets,
    python_lexer::{Token, unprefixed},
    python_loader_flow::Line,
    python_loader_scopes::Kind,
    python_patterns::CasePattern,
    python_sequences::with_items,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(crate) struct ScopeLocals<'a> {
    pub(crate) names: BTreeSet<&'a str>,
    pub(crate) declarations: Vec<(&'a str, Kind)>,
}

pub(crate) fn scope_locals<'a>(lines: &[Line<'_, 'a>]) -> BTreeMap<usize, ScopeLocals<'a>> {
    let mut scopes = BTreeMap::new();
    let mut active = Vec::new();
    for (index, &(width, line)) in lines.iter().enumerate() {
        while active.last().is_some_and(|(indent, _)| *indent >= width) {
            active.pop();
        }
        let header = compound_header(line);
        if let Some(&(_, outer)) = active.last() {
            let scope: &mut ScopeLocals = scopes.entry(outer).or_default();
            match header {
                Some((Block::Scope, colon)) => {
                    scope.names.extend(scope_name(line));
                    scope.names.extend(walrus_names(&line[..colon]));
                }
                Some((Block::Branch, colon)) => {
                    scope.names.extend(branch_targets(&line[..colon]));
                    scope.statements(&line[colon + 1..]);
                }
                None => scope.statements(line),
            }
        }
        if let Some((Block::Scope, colon)) = header {
            active.push((width, index));
            scopes
                .entry(index)
                .or_default()
                .statements(&line[colon + 1..]);
        }
    }
    scopes.retain(|_, scope| !scope.names.is_empty() || !scope.declarations.is_empty());
    scopes
}

fn scope_name<'a>(line: &[Token<'a>]) -> Option<&'a str> {
    match unprefixed(line) {
        [Token::Name("def" | "class"), Token::Name(name), ..] => Some(name),
        _ => None,
    }
}

fn walrus_names<'a>(tokens: &[Token<'a>]) -> impl Iterator<Item = &'a str> {
    walrus_targets(tokens).into_iter().map(|(name, _)| name)
}

fn branch_targets<'a>(header: &[Token<'a>]) -> BTreeSet<&'a str> {
    let mut names = walrus_names(header).collect::<BTreeSet<_>>();
    match unprefixed(header) {
        [Token::Name("for"), targets @ ..] => {
            let end = top_level_position(targets, Token::Name("in")).unwrap_or(targets.len());
            names.extend(target_names(&targets[..end]));
        }
        [Token::Name("with"), items @ ..] => {
            for (_, target) in with_items(items) {
                names.extend(target.map(target_names).unwrap_or_default());
            }
        }
        [Token::Name("except"), rest @ ..] => {
            for pair in rest.windows(2) {
                if let [Token::Name("as"), Token::Name(name)] = pair {
                    names.insert(name);
                }
            }
        }
        header => {
            if let Some(pattern) = CasePattern::parse(header) {
                names.extend(pattern.captures);
            }
        }
    }
    names
}

impl<'a> ScopeLocals<'a> {
    fn statements(&mut self, line: &[Token<'a>]) {
        let names = &mut self.names;
        for statement in line.split(|token| *token == Token::Semicolon) {
            names.extend(walrus_names(statement));
            match statement {
                [Token::Name("import"), rest @ ..] => names.extend(imported(rest)),
                [Token::Name("from"), rest @ ..] => {
                    if let Some(import) = top_level_position(rest, Token::Name("import"))
                        && !rest[import..].contains(&Token::Star)
                    {
                        names.extend(imported(&rest[import + 1..]));
                    }
                }
                [Token::Name("del"), rest @ ..] => names.extend(target_names(rest)),
                [Token::Name(keyword @ ("global" | "nonlocal")), rest @ ..] => {
                    let owner = if *keyword == "global" {
                        Kind::Module
                    } else {
                        Kind::Function
                    };
                    self.declarations
                        .extend(rest.iter().filter_map(|token| Some((token.name()?, owner))));
                }
                statement => names.extend(written(statement)),
            }
        }
    }
}

fn imported<'a>(names: &[Token<'a>]) -> Vec<&'a str> {
    names
        .split(|token| *token == Token::Comma)
        .filter_map(
            |part| match part.iter().position(|token| *token == Token::Name("as")) {
                Some(alias) => part.get(alias + 1)?.name(),
                None => part.iter().find_map(|token| token.name()),
            },
        )
        .collect()
}

fn written<'a>(statement: &[Token<'a>]) -> Vec<&'a str> {
    if let Some(operator) = top_level_position(statement, Token::PlusEquals) {
        return target_names(&statement[..operator]);
    }
    let colon = top_level_position(statement, Token::Colon);
    let equals = top_level_position(statement, Token::Equals);
    match (colon, equals) {
        (Some(colon), equals) if equals.is_none_or(|equals| colon < equals) => {
            match &statement[..colon] {
                [Token::Name(name)] if *name != "lambda" => vec![*name],
                _ => Vec::new(),
            }
        }
        _ => assignment_targets(statement),
    }
}

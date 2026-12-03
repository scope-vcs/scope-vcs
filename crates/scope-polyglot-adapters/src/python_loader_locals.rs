use crate::{
    python_exports::{
        Block, assignment_targets, compound_header, target_names, top_level_position,
    },
    python_expression_locals::walrus_targets,
    python_lexer::Token,
    python_loader_flow::Line,
    python_patterns::CasePattern,
    python_sequences::with_items,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type ScopeLocals<'a> = BTreeMap<usize, BTreeSet<&'a str>>;

pub(crate) fn scope_locals<'a>(lines: &[Line<'_, 'a>]) -> ScopeLocals<'a> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, (width, line))| {
            let [Token::Name("def" | "class"), ..] = unprefixed(line) else {
                return None;
            };
            let (_, colon) = compound_header(line)?;
            let mut names = statement_targets(&line[colon + 1..]);
            let mut nested = None;
            for (inner, line) in lines[index + 1..]
                .iter()
                .take_while(|(inner, _)| inner > width)
            {
                if nested.is_some_and(|nested| inner > nested) {
                    continue;
                }
                nested = None;
                match compound_header(line) {
                    Some((Block::Scope, colon)) => {
                        nested = Some(inner);
                        names.extend(scope_name(line));
                        names.extend(walrus_names(&line[..colon]));
                    }
                    Some((Block::Branch, colon)) => {
                        names.extend(branch_targets(&line[..colon]));
                        names.extend(statement_targets(&line[colon + 1..]));
                    }
                    None => names.extend(statement_targets(line)),
                }
            }
            (!names.is_empty()).then_some((index, names))
        })
        .collect()
}

fn unprefixed<'t, 'a>(line: &'t [Token<'a>]) -> &'t [Token<'a>] {
    match line {
        [Token::Name("async"), rest @ ..] => rest,
        line => line,
    }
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

fn statement_targets<'a>(line: &[Token<'a>]) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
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
            [Token::Name("global" | "nonlocal"), ..] => {}
            statement => names.extend(written(statement)),
        }
    }
    names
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

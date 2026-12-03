use crate::{python_exports::target_names, python_lexer::Token};
use std::ops::Range;

struct Scope<'a> {
    range: Range<usize>,
    names: Vec<(&'a str, Vec<Range<usize>>)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lookup {
    pub(crate) deferred: bool,
    pub(crate) skips_classes: bool,
}

pub(crate) struct ExpressionLocals<'a> {
    scopes: Vec<Scope<'a>>,
    parameters: Vec<usize>,
    deferred: Vec<Range<usize>>,
    nested: Vec<Range<usize>>,
}

impl<'a> ExpressionLocals<'a> {
    pub(crate) fn new(tokens: &[Token<'a>]) -> Self {
        let mut scopes = Vec::new();
        let mut parameters = Vec::new();
        let mut deferred = Vec::new();
        let mut nested = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            if *token == Token::Name("lambda") {
                if let Some((body, declared)) = lambda_signature(tokens, index) {
                    parameters.extend(declared.iter().map(|(parameter, _)| *parameter));
                    deferred.push(body.clone());
                    nested.push(body.clone());
                    scopes.push(lambda(tokens, body, declared));
                }
            } else if let Token::Open(bracket) = token
                && let Some(found) = comprehension(tokens, index)
            {
                let bodies = found.iter().map(|scope| scope.range.clone());
                if *bracket == b'(' {
                    deferred.extend(bodies.clone());
                }
                nested.extend(bodies);
                scopes.extend(found);
            }
        }
        Self {
            scopes,
            parameters,
            deferred,
            nested,
        }
    }

    pub(crate) fn deferred(&self, index: usize) -> bool {
        self.deferred.iter().any(|body| body.contains(&index))
    }

    pub(crate) fn lookup(&self, index: usize) -> Lookup {
        Lookup {
            deferred: self.deferred(index),
            skips_classes: self.nested.iter().any(|body| body.contains(&index)),
        }
    }

    pub(crate) fn declares(&self, index: usize) -> bool {
        self.parameters.contains(&index)
    }

    pub(crate) fn shadows(&self, index: usize, name: &str) -> bool {
        self.bound(index, name).next().is_some()
    }

    pub(crate) fn sources<'s>(
        &'s self,
        index: usize,
        name: &'s str,
    ) -> impl Iterator<Item = Range<usize>> + 's {
        self.bound(index, name).flatten().cloned()
    }

    fn bound<'s>(
        &'s self,
        index: usize,
        name: &'s str,
    ) -> impl Iterator<Item = &'s Vec<Range<usize>>> + 's {
        self.scopes
            .iter()
            .filter(move |scope| scope.range.contains(&index))
            .flat_map(|scope| &scope.names)
            .filter(move |(bound, _)| *bound == name)
            .map(|(_, sources)| sources)
    }
}

pub(crate) fn walrus_targets<'a>(tokens: &[Token<'a>]) -> Vec<(&'a str, Range<usize>)> {
    walrus_targets_within(tokens, 0..tokens.len())
}

fn walrus_targets_within<'a>(
    tokens: &[Token<'a>],
    within: Range<usize>,
) -> Vec<(&'a str, Range<usize>)> {
    let lambdas = within
        .clone()
        .filter(|index| tokens[*index] == Token::Name("lambda"))
        .filter_map(|index| lambda_signature(tokens, index))
        .map(|(body, _)| body)
        .collect::<Vec<_>>();
    tokens[within.clone()]
        .windows(2)
        .enumerate()
        .map(|(offset, pair)| (within.start + offset, pair))
        .filter(|(index, _)| !lambdas.iter().any(|body| body.contains(index)))
        .filter_map(|(index, pair)| match pair {
            [Token::Name(name), Token::Walrus] => {
                let value = index + 2;
                let end = expression_end(tokens, value, |token| {
                    matches!(token, Token::Comma | Token::Name("for"))
                });
                Some((*name, value..end))
            }
            _ => None,
        })
        .collect()
}

fn lambda<'a>(
    tokens: &[Token<'a>],
    body: Range<usize>,
    parameters: Vec<(usize, Option<Range<usize>>)>,
) -> Scope<'a> {
    let mut names = parameters
        .into_iter()
        .filter_map(|(index, default)| Some((tokens[index].name()?, default.into_iter().collect())))
        .collect::<Vec<_>>();
    names.extend(
        walrus_targets_within(tokens, body.clone())
            .into_iter()
            .map(|(name, value)| (name, vec![value])),
    );
    Scope { range: body, names }
}

type LambdaParameter = (usize, Option<Range<usize>>);

fn lambda_signature(
    tokens: &[Token<'_>],
    start: usize,
) -> Option<(Range<usize>, Vec<LambdaParameter>)> {
    let mut parameters = Vec::new();
    let mut depth = 0_usize;
    let mut nested = 0_usize;
    let mut expecting = true;
    let mut colon = None;
    for (index, token) in tokens.iter().enumerate().skip(start + 1) {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close {
            depth = depth.checked_sub(1)?;
        } else if depth > 0 {
        } else if *token == Token::Name("lambda") {
            nested += 1;
        } else if *token == Token::Colon && nested > 0 {
            nested -= 1;
        } else if *token == Token::Colon {
            close_default(&mut parameters, index);
            colon = Some(index);
            break;
        } else if nested > 0 || *token == Token::Star {
        } else if *token == Token::Comma {
            close_default(&mut parameters, index);
            expecting = true;
        } else if *token == Token::Equals
            && let Some((_, default)) = parameters.last_mut()
        {
            *default = Some(index + 1..index + 1);
        } else {
            if let (Token::Name(_), true) = (token, expecting) {
                parameters.push((index, None));
            }
            expecting = false;
        }
    }
    let body = colon? + 1;
    let end = expression_end(tokens, body, |token| {
        matches!(token, Token::Comma | Token::Name("for"))
    });
    Some((body..end, parameters))
}

fn close_default(parameters: &mut [LambdaParameter], end: usize) {
    if let Some((_, Some(default))) = parameters.last_mut()
        && default.start == default.end
    {
        default.end = end;
    }
}

fn comprehension<'a>(tokens: &[Token<'a>], open: usize) -> Option<[Scope<'a>; 2]> {
    let close = expression_end(tokens, open + 1, |_| false);
    let inner = open + 1..close;
    let mut names = Vec::new();
    let mut iterable_start = None;
    let mut iterable_end = close;
    let mut depth = 0_usize;
    let mut target_start = None;
    let mut sources = Vec::<Range<usize>>::new();
    for index in inner.clone() {
        let token = tokens[index];
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if token == Token::Close {
            depth = depth.saturating_sub(1);
        } else if depth > 0 {
        } else if matches!(token, Token::Name("for" | "if")) {
            if iterable_start.is_some() && iterable_end == close {
                iterable_end = index;
            }
            if let Some(source) = sources.last_mut().filter(|source| source.end == close) {
                source.end = index;
            }
            if token == Token::Name("for") {
                target_start = Some(index + 1);
            }
        } else if let (Token::Name("in"), Some(start)) = (token, target_start) {
            target_start = None;
            names.extend(target_names(&tokens[start..index]));
            iterable_start.get_or_insert(index + 1);
            sources.push(index + 1..close);
        }
    }
    let iterable_start = iterable_start?;
    let mut names = names
        .into_iter()
        .map(|name| (name, sources.clone()))
        .collect::<Vec<_>>();
    if tokens[open] == Token::Open(b'(') {
        let body = [inner.start..iterable_start, iterable_end..inner.end];
        names.extend(body.into_iter().flat_map(|range| {
            walrus_targets_within(tokens, range)
                .into_iter()
                .map(|(name, value)| (name, vec![value]))
        }));
    }
    Some([
        Scope {
            range: inner.start..iterable_start,
            names: names.clone(),
        },
        Scope {
            range: iterable_end..inner.end,
            names,
        },
    ])
}

fn expression_end(tokens: &[Token<'_>], start: usize, ends: impl Fn(Token<'_>) -> bool) -> usize {
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close && depth == 0 {
            return index;
        } else if *token == Token::Close {
            depth -= 1;
        } else if depth == 0 && ends(*token) {
            return index;
        }
    }
    tokens.len()
}

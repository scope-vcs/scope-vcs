use crate::{python_exports::top_level_position, python_lexer::Token};

pub(crate) fn grouped<'t, 'a>(tokens: &'t [Token<'a>]) -> Option<(u8, &'t [Token<'a>])> {
    let [Token::Open(open), inner @ .., Token::Close] = tokens else {
        return None;
    };
    (group_end(tokens) == tokens.len() - 1).then_some((*open, inner))
}

pub(crate) fn comma_separated<'t, 'a>(
    mut rest: &'t [Token<'a>],
) -> impl Iterator<Item = &'t [Token<'a>]> {
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let comma = top_level_position(rest, Token::Comma).unwrap_or(rest.len());
        let item = &rest[..comma];
        rest = rest.get(comma + 1..).unwrap_or_default();
        Some(item)
    })
}

pub(crate) fn unparenthesized<'t, 'a>(mut tokens: &'t [Token<'a>]) -> &'t [Token<'a>] {
    while let Some((b'(', inner)) = grouped(tokens) {
        if inner.is_empty() || top_level_position(inner, Token::Comma).is_some() {
            break;
        }
        tokens = inner;
    }
    tokens
}

pub(crate) fn elements<'t, 'a>(tokens: &'t [Token<'a>]) -> Option<Vec<&'t [Token<'a>]>> {
    let tokens = unparenthesized(tokens);
    let sequence = match grouped(tokens) {
        _ if top_level_position(tokens, Token::Comma).is_some() => tokens,
        Some((b'(' | b'[', inner)) => inner,
        _ => return None,
    };
    Some(comma_separated(sequence).collect())
}

pub(crate) fn starred(element: &[Token<'_>]) -> bool {
    element.first() == Some(&Token::Star)
}

pub(crate) type WithItem<'t, 'a> = (&'t [Token<'a>], Option<&'t [Token<'a>]>);

pub(crate) fn with_items<'t, 'a>(
    header: &'t [Token<'a>],
) -> impl Iterator<Item = WithItem<'t, 'a>> {
    let items = match grouped(header) {
        Some((b'(', inner)) => inner,
        _ => header,
    };
    comma_separated(items)
        .filter(|item| !item.is_empty())
        .map(|item| match top_level_position(item, Token::Name("as")) {
            Some(alias) => (&item[..alias], Some(&item[alias + 1..])),
            None => (item, None),
        })
}

fn group_end(tokens: &[Token<'_>]) -> usize {
    top_level_position(tokens, Token::Close).unwrap_or(tokens.len())
}

fn without_type_parameters<'t, 'a>(signature: &'t [Token<'a>]) -> &'t [Token<'a>] {
    match signature.first() {
        Some(Token::Open(b'[')) => signature
            .get(group_end(signature) + 1..)
            .unwrap_or_default(),
        _ => signature,
    }
}

pub(crate) fn assigned_value<'t, 'a>(mut value: &'t [Token<'a>]) -> &'t [Token<'a>] {
    while let [Token::Name(_), Token::Walrus, rest @ ..] = unparenthesized(value) {
        value = rest;
    }
    value
}

pub(crate) fn parameters<'t, 'a>(signature: &'t [Token<'a>]) -> Vec<(&'a str, &'t [Token<'a>])> {
    let signature = without_type_parameters(signature);
    let Some(Token::Open(b'(')) = signature.first() else {
        return Vec::new();
    };
    let end = group_end(signature);
    comma_separated(&signature[1..end])
        .filter_map(|parameter| {
            let stars = parameter
                .iter()
                .take_while(|token| **token == Token::Star)
                .count();
            let [Token::Name(name), tail @ ..] = &parameter[stars..] else {
                return None;
            };
            let default = top_level_position(tail, Token::Equals)
                .map_or(&[][..], |equals| &tail[equals + 1..]);
            Some((*name, default))
        })
        .collect()
}

pub(crate) fn dotted_path<'a>(tokens: &[Token<'a>]) -> Option<Vec<&'a str>> {
    match unparenthesized(tokens) {
        [Token::Name(name)] => Some(vec![*name]),
        [owner @ .., Token::Dot, Token::Name(member)] => {
            let mut path = dotted_path(owner)?;
            path.push(member);
            Some(path)
        }
        _ => None,
    }
}

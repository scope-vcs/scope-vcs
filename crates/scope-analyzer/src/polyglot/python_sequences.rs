use super::{python_exports::top_level_position, python_lexer::Token};

fn grouped<'t, 'a>(tokens: &'t [Token<'a>]) -> Option<(u8, &'t [Token<'a>])> {
    let [Token::Open(open), inner @ .., Token::Close] = tokens else {
        return None;
    };
    let mut depth = 0_usize;
    for token in inner {
        match token {
            Token::Open(_) => depth += 1,
            Token::Close => depth = depth.checked_sub(1)?,
            Token::Name(_)
            | Token::Str(_)
            | Token::Dot
            | Token::Comma
            | Token::Colon
            | Token::Semicolon
            | Token::Star
            | Token::Equals
            | Token::PlusEquals
            | Token::Walrus
            | Token::Newline
            | Token::Indent(_)
            | Token::Other => {}
        }
    }
    (depth == 0).then_some((*open, inner))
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
    let mut parts = Vec::new();
    let mut rest = sequence;
    while let Some(comma) = top_level_position(rest, Token::Comma) {
        parts.push(&rest[..comma]);
        rest = &rest[comma + 1..];
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    Some(parts)
}

pub(crate) fn starred(element: &[Token<'_>]) -> bool {
    element.first() == Some(&Token::Star)
}

pub(crate) type WithItem<'t, 'a> = (&'t [Token<'a>], Option<&'t [Token<'a>]>);

pub(crate) fn with_items<'t, 'a>(header: &'t [Token<'a>]) -> Vec<WithItem<'t, 'a>> {
    let mut rest = match grouped(header) {
        Some((b'(', inner)) => inner,
        _ => header,
    };
    let mut items = Vec::new();
    loop {
        let comma = top_level_position(rest, Token::Comma).unwrap_or(rest.len());
        let item = &rest[..comma];
        match top_level_position(item, Token::Name("as")) {
            Some(alias) => items.push((&item[..alias], Some(&item[alias + 1..]))),
            None if !item.is_empty() => items.push((item, None)),
            None => {}
        }
        let Some(next) = rest.get(comma + 1..) else {
            return items;
        };
        rest = next;
    }
}

fn group_end(tokens: &[Token<'_>]) -> usize {
    let mut depth = 0_usize;
    tokens
        .iter()
        .position(|token| {
            if matches!(token, Token::Open(_)) {
                depth += 1;
            } else if *token == Token::Close {
                depth = depth.saturating_sub(1);
            }
            depth == 0
        })
        .unwrap_or(tokens.len())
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
    let mut found = Vec::new();
    let mut rest = &signature[1..end];
    loop {
        let comma = top_level_position(rest, Token::Comma).unwrap_or(rest.len());
        let stars = rest[..comma]
            .iter()
            .take_while(|token| **token == Token::Star)
            .count();
        if let [Token::Name(name), tail @ ..] = &rest[stars..comma] {
            let default = top_level_position(tail, Token::Equals)
                .map_or(&[][..], |equals| &tail[equals + 1..]);
            found.push((*name, default));
        }
        let Some(next) = rest.get(comma + 1..) else {
            return found;
        };
        rest = next;
    }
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

use crate::{python_exports::top_level_position, python_lexer::Token};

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

use super::{python_lexer::Token, python_loader_values::Callee};

const PREFIX_KEYWORDS: &[&str] = &[
    "and", "assert", "await", "elif", "else", "for", "from", "if", "in", "is", "not", "or",
    "raise", "return", "while", "with", "yield",
];

pub(crate) fn callee_before<'a>(tokens: &[Token<'a>], open: usize) -> Option<(Callee<'a>, usize)> {
    let (path, start) = reference(tokens, open)?;
    let preceded = start.checked_sub(1).map(|previous| tokens[previous]);
    match (path.as_slice(), preceded) {
        ([_], Some(Token::Name("def" | "class"))) => None,
        ([name], _) => Some((Callee::Name(tokens[*name].name()?), *name)),
        ([owner, member], _) => Some((
            Callee::Attribute(tokens[*owner].name()?, tokens[*member].name()?),
            *owner,
        )),
        _ => None,
    }
}

fn reference(tokens: &[Token<'_>], end: usize) -> Option<(Vec<usize>, usize)> {
    let last = end.checked_sub(1)?;
    if tokens[last] == Token::Close {
        let open = opening(tokens, last)?;
        let (path, start) = reference(tokens, last)?;
        let applied = open.checked_sub(1).is_some_and(|previous| {
            let token = tokens[previous];
            token.name().map_or(
                matches!(token, Token::Close | Token::Str(_) | Token::Dot),
                |name| !PREFIX_KEYWORDS.contains(&name),
            )
        });
        return (tokens[open] == Token::Open(b'(') && start == open + 1 && !applied)
            .then_some((path, open));
    }
    tokens[last].name()?;
    if last > 0 && tokens[last - 1] == Token::Dot {
        let (mut path, start) = reference(tokens, last - 1)?;
        path.push(last);
        return Some((path, start));
    }
    Some((vec![last], last))
}

fn opening(tokens: &[Token<'_>], close: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for index in (0..=close).rev() {
        if tokens[index] == Token::Close {
            depth += 1;
        } else if matches!(tokens[index], Token::Open(_)) {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

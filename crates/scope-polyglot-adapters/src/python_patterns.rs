use crate::{python_exports::top_level_position, python_lexer::Token};

const NON_CAPTURES: &[&str] = &[
    "_", "True", "False", "None", "as", "or", "and", "not", "in", "is",
];

pub(crate) struct CasePattern<'t, 'a> {
    pub(crate) captures: Vec<&'a str>,
    pub(crate) guard: &'t [Token<'a>],
}

impl<'t, 'a> CasePattern<'t, 'a> {
    pub(crate) fn parse(header: &'t [Token<'a>]) -> Option<Self> {
        let [Token::Name("case"), rest @ ..] = header else {
            return None;
        };
        let (pattern, guard) = match top_level_position(rest, Token::Name("if")) {
            Some(guard) => (&rest[..guard], &rest[guard..]),
            None => (rest, &rest[rest.len()..]),
        };
        let captures = pattern
            .iter()
            .enumerate()
            .filter_map(|(index, token)| {
                let name = token.name()?;
                let previous = index.checked_sub(1).map(|previous| pattern[previous]);
                let next = pattern.get(index + 1).copied();
                let captured = !NON_CAPTURES.contains(&name)
                    && !name.starts_with(|first: char| first.is_ascii_digit())
                    && previous != Some(Token::Dot)
                    && !matches!(next, Some(Token::Dot | Token::Open(b'(') | Token::Equals));
                captured.then_some(name)
            })
            .collect();
        Some(Self { captures, guard })
    }
}

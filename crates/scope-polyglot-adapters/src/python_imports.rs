use crate::python_lexer::Token;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportRequest {
    pub(crate) level: usize,
    pub(crate) module: String,
    pub(crate) member: Option<String>,
}

impl ImportRequest {
    pub(crate) fn describe(&self) -> String {
        let dots = ".".repeat(self.level);
        match &self.member {
            Some(member) => format!("from {dots}{} import {member}", self.module),
            None => format!("{dots}{}", self.module),
        }
    }
}

pub(crate) fn import_requests(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut requests = statements(tokens)
        .into_iter()
        .map(|statement| {
            statement
                .strip_prefix(&[Token::Indent])
                .unwrap_or(statement)
        })
        .flat_map(|statement| match statement.split_first() {
            Some((Token::Name("import"), rest)) => parse_import(rest),
            Some((Token::Name("from"), rest)) => parse_from(rest),
            Some(_) | None => Vec::new(),
        })
        .map(Ok)
        .collect::<Vec<_>>();
    requests.extend(dynamic_imports(tokens));
    requests
}

fn statements<'t, 'a>(tokens: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let mut statements = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close {
            depth = depth.saturating_sub(1);
        } else if matches!(token, Token::Newline | Token::Semicolon)
            || (depth == 0 && *token == Token::Colon)
        {
            statements.push(&tokens[start..index]);
            start = index + 1;
        }
    }
    statements.push(&tokens[start..]);
    statements
}

pub(crate) fn dotted_name(tokens: &[Token<'_>]) -> (String, usize) {
    let mut segments = Vec::new();
    let mut index = 0;
    while let Some(Token::Name(word)) = tokens.get(index) {
        if *word == "import" {
            break;
        }
        segments.push(*word);
        index += 1;
        if tokens.get(index) != Some(&Token::Dot) {
            break;
        }
        index += 1;
    }
    (segments.join("."), index)
}

fn parse_import(rest: &[Token<'_>]) -> Vec<ImportRequest> {
    rest.split(|token| *token == Token::Comma)
        .map(|part| dotted_name(part).0)
        .filter(|module| !module.is_empty())
        .map(|module| ImportRequest {
            level: 0,
            module,
            member: None,
        })
        .collect()
}

fn parse_from(rest: &[Token<'_>]) -> Vec<ImportRequest> {
    let level = rest
        .iter()
        .take_while(|token| **token == Token::Dot)
        .count();
    let (module, used) = dotted_name(&rest[level..]);
    let Some((Token::Name("import"), names)) = rest[level + used..].split_first() else {
        return Vec::new();
    };
    if level == 0 && module.is_empty() {
        return Vec::new();
    }
    if names.contains(&Token::Star) {
        return vec![ImportRequest {
            level,
            module,
            member: None,
        }];
    }
    names
        .split(|token| *token == Token::Comma)
        .filter_map(|part| part.iter().find_map(|token| token.name()))
        .map(|member| ImportRequest {
            level,
            module: module.clone(),
            member: Some(member.to_owned()),
        })
        .collect()
}

fn dynamic_imports(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut requests = Vec::new();
    for (index, window) in tokens.windows(2).enumerate() {
        let [Token::Name(callee), Token::Open(b'(')] = window else {
            continue;
        };
        let defined = index
            .checked_sub(1)
            .is_some_and(|previous| tokens[previous] == Token::Name("def"));
        if defined || !matches!(*callee, "import_module" | "__import__") {
            continue;
        }
        let literal = match (tokens.get(index + 2), tokens.get(index + 3)) {
            (
                Some(Token::Str {
                    value,
                    formatted: false,
                }),
                Some(Token::Comma | Token::Close),
            ) => Some(*value),
            _ => None,
        };
        requests.push(match literal {
            Some(module) if is_absolute_module(module) => Ok(ImportRequest {
                level: 0,
                module: module.to_owned(),
                member: None,
            }),
            Some(module) => Err(format!("unsupported dynamic import literal: {module}")),
            None => Err(format!(
                "dynamic import with a non-literal module: {callee}"
            )),
        });
    }
    requests
}

fn is_absolute_module(module: &str) -> bool {
    !module.is_empty()
        && module.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '_')
        })
}

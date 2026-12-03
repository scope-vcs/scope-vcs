use crate::python_lexer::Token;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportRequest {
    pub(crate) level: usize,
    pub(crate) module: String,
    pub(crate) member: Option<String>,
    pub(crate) wildcard: bool,
}

impl ImportRequest {
    pub(crate) fn describe(&self) -> String {
        let dots = ".".repeat(self.level);
        match &self.member {
            Some(member) => format!("from {dots}{} import {member}", self.module),
            None if self.wildcard => format!("from {dots}{} import *", self.module),
            None => format!("{dots}{}", self.module),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loader {
    ImportModule,
    BuiltinImport,
}

impl Loader {
    fn of(module: &str, member: &str) -> Option<Self> {
        match (module, member) {
            ("importlib", "import_module") => Some(Self::ImportModule),
            ("builtins", "__import__") => Some(Self::BuiltinImport),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct LoaderBindings<'a> {
    modules: BTreeMap<&'a str, &'a str>,
    functions: BTreeMap<&'a str, Loader>,
}

impl<'a> LoaderBindings<'a> {
    fn new() -> Self {
        Self {
            modules: BTreeMap::new(),
            functions: BTreeMap::from([("__import__", Loader::BuiltinImport)]),
        }
    }

    fn import(&mut self, rest: &[Token<'a>]) {
        for part in rest.split(|token| *token == Token::Comma) {
            let mut words = part.iter().filter_map(|token| token.name());
            let Some(first) = words.next() else {
                continue;
            };
            let dotted = part.contains(&Token::Dot);
            match (words.next(), words.next()) {
                (Some("as"), Some(alias)) if !dotted => {
                    self.modules.insert(alias, first);
                }
                (Some("as"), Some(_)) => {}
                _ => {
                    self.modules.insert(first, first);
                }
            }
        }
    }

    fn from(&mut self, rest: &[Token<'a>]) {
        let [Token::Name(module), Token::Name("import"), names @ ..] = rest else {
            return;
        };
        for part in names.split(|token| *token == Token::Comma) {
            let mut words = part.iter().filter_map(|token| token.name());
            let Some(Some(loader)) = words.next().map(|member| Loader::of(module, member)) else {
                continue;
            };
            let bound = match (words.next(), words.next()) {
                (Some("as"), Some(alias)) => alias,
                _ => loader_member(loader),
            };
            self.functions.insert(bound, loader);
        }
    }

    fn callee(&self, tokens: &[Token<'a>], index: usize) -> Option<(Loader, &'a str)> {
        let Token::Name(name) = tokens[index] else {
            return None;
        };
        let previous = index.checked_sub(1).map(|previous| tokens[previous]);
        if previous == Some(Token::Name("def")) {
            return None;
        }
        if previous != Some(Token::Dot) {
            return self.functions.get(name).map(|loader| (*loader, name));
        }
        let owner = index.checked_sub(2).map(|owner| tokens[owner])?;
        let qualified = index
            .checked_sub(3)
            .is_some_and(|before| tokens[before] == Token::Dot);
        let (Token::Name(alias), false) = (owner, qualified) else {
            return None;
        };
        let module = self.modules.get(alias)?;
        Loader::of(module, name).map(|loader| (loader, name))
    }
}

fn loader_member(loader: Loader) -> &'static str {
    match loader {
        Loader::ImportModule => "import_module",
        Loader::BuiltinImport => "__import__",
    }
}

pub(crate) fn import_requests(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut bindings = LoaderBindings::new();
    let mut requests = Vec::new();
    for statement in statements(tokens) {
        let statement = match statement {
            [Token::Indent(_), rest @ ..] => rest,
            statement => statement,
        };
        match statement.split_first() {
            Some((Token::Name("import"), rest)) => {
                bindings.import(rest);
                requests.extend(parse_import(rest).into_iter().map(Ok));
            }
            Some((Token::Name("from"), rest)) => {
                bindings.from(rest);
                requests.extend(parse_from(rest).into_iter().map(Ok));
            }
            Some(_) | None => {}
        }
    }
    requests.extend(dynamic_imports(tokens, &bindings));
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
            wildcard: false,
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
            wildcard: true,
        }];
    }
    names
        .split(|token| *token == Token::Comma)
        .filter_map(|part| part.iter().find_map(|token| token.name()))
        .map(|member| ImportRequest {
            level,
            module: module.clone(),
            member: Some(member.to_owned()),
            wildcard: false,
        })
        .collect()
}

fn dynamic_imports(
    tokens: &[Token<'_>],
    bindings: &LoaderBindings<'_>,
) -> Vec<Result<ImportRequest, String>> {
    let mut requests = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if tokens.get(index + 1) != Some(&Token::Open(b'(')) || token.name().is_none() {
            continue;
        }
        let Some((loader, callee)) = bindings.callee(tokens, index) else {
            continue;
        };
        let arguments = call_arguments(&tokens[index + 2..]);
        match loader {
            Loader::ImportModule => requests.push(dynamic_import(callee, &arguments)),
            Loader::BuiltinImport => requests.extend(builtin_import(callee, &arguments)),
        }
    }
    requests
}

fn call_arguments<'t, 'a>(tokens: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let mut arguments = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close && depth == 0 {
            arguments.push(&tokens[start..index]);
            break;
        } else if *token == Token::Close {
            depth -= 1;
        } else if *token == Token::Comma && depth == 0 {
            arguments.push(&tokens[start..index]);
            start = index + 1;
        }
    }
    arguments.retain(|argument| !argument.is_empty());
    arguments
}

fn literal<'a>(argument: Option<&[Token<'a>]>) -> Option<&'a str> {
    match argument? {
        [
            Token::Str {
                value,
                formatted: false,
            },
        ] => Some(value),
        _ => None,
    }
}

fn keyword<'t, 'a>(arguments: &[&'t [Token<'a>]], name: &str) -> Option<&'t [Token<'a>]> {
    arguments.iter().find_map(|argument| match argument {
        [Token::Name(keyword), Token::Other, value @ ..] if *keyword == name => Some(value),
        _ => None,
    })
}

fn argument<'t, 'a>(
    arguments: &[&'t [Token<'a>]],
    position: usize,
    name: &str,
) -> Option<&'t [Token<'a>]> {
    keyword(arguments, name).or_else(|| {
        arguments
            .iter()
            .filter(|argument| !matches!(argument, [Token::Name(_), Token::Other, ..]))
            .nth(position)
            .copied()
    })
}

fn dynamic_import(callee: &str, arguments: &[&[Token<'_>]]) -> Result<ImportRequest, String> {
    let Some(module) = literal(argument(arguments, 0, "name")) else {
        return Err(format!(
            "dynamic import with a non-literal module: {callee}"
        ));
    };
    if is_absolute_module(module) {
        return Ok(absolute(module));
    }
    let relative = module.trim_start_matches('.');
    let level = module.len() - relative.len();
    if level > 0 && (relative.is_empty() || is_absolute_module(relative)) {
        let Some(package) = literal(argument(arguments, 1, "package")) else {
            return Err(format!(
                "dynamic relative import {module} with a non-literal package: {callee}"
            ));
        };
        let mut base = package.split('.').collect::<Vec<_>>();
        if is_absolute_module(package) && level <= base.len() {
            base.truncate(base.len() + 1 - level);
            base.extend(relative.split('.').filter(|segment| !segment.is_empty()));
            return Ok(absolute(&base.join(".")));
        }
    }
    Err(format!("unsupported dynamic import literal: {module}"))
}

enum FromList<'a> {
    Empty,
    Names(Vec<&'a str>),
    Dynamic,
}

fn from_list<'a>(argument: Option<&[Token<'a>]>) -> FromList<'a> {
    let Some(argument) = argument else {
        return FromList::Empty;
    };
    let [Token::Open(_), items @ .., Token::Close] = argument else {
        return match argument {
            [Token::Name("None")] => FromList::Empty,
            _ => FromList::Dynamic,
        };
    };
    let mut names = Vec::new();
    for item in items.split(|token| *token == Token::Comma) {
        match item {
            [] => {}
            [
                Token::Str {
                    value,
                    formatted: false,
                },
            ] => names.push(*value),
            _ => return FromList::Dynamic,
        }
    }
    if names.is_empty() {
        FromList::Empty
    } else {
        FromList::Names(names)
    }
}

fn import_level(argument: Option<&[Token<'_>]>) -> Option<usize> {
    match argument {
        None => Some(0),
        Some([Token::Name(digits)]) => digits.parse().ok(),
        Some(_) => None,
    }
}

fn builtin_import(callee: &str, arguments: &[&[Token<'_>]]) -> Vec<Result<ImportRequest, String>> {
    let Some(module) = literal(argument(arguments, 0, "name")) else {
        return vec![Err(format!(
            "dynamic import with a non-literal module: {callee}"
        ))];
    };
    let Some(level) = import_level(argument(arguments, 4, "level")) else {
        return vec![Err(format!(
            "dynamic import of {module} with a non-literal level: {callee}"
        ))];
    };
    if !(is_absolute_module(module) || (level > 0 && module.is_empty())) {
        return vec![Err(format!("unsupported dynamic import literal: {module}"))];
    }
    let request = |member: Option<&str>, wildcard: bool| ImportRequest {
        level,
        module: module.to_owned(),
        member: member.map(ToOwned::to_owned),
        wildcard,
    };
    match from_list(argument(arguments, 3, "fromlist")) {
        FromList::Empty => vec![Ok(request(None, false))],
        FromList::Names(names) => names
            .into_iter()
            .map(|name| {
                Ok(if name == "*" {
                    request(None, true)
                } else {
                    request(Some(name), false)
                })
            })
            .collect(),
        FromList::Dynamic => vec![
            Ok(request(None, false)),
            Err(format!(
                "dynamic import of {module} with a non-literal fromlist: {callee}"
            )),
        ],
    }
}

fn absolute(module: &str) -> ImportRequest {
    ImportRequest {
        level: 0,
        module: module.to_owned(),
        member: None,
        wildcard: false,
    }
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

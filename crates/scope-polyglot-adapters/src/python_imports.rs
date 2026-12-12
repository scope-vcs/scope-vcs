use std::borrow::Cow;

use crate::{
    python_exports::top_level_position,
    python_lexer::Token,
    python_loader_values::Loader,
    python_loaders::dynamic_imports,
    python_sequences::{comma_separated, grouped},
    python_strings::string_value,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportRequest {
    pub(crate) level: usize,
    pub(crate) module: String,
    pub(crate) member: Option<String>,
    pub(crate) wildcard: bool,
}

impl ImportRequest {
    pub(crate) fn describe(&self) -> String {
        let dots = relative_prefix(self.level);
        match &self.member {
            Some(member) => format!(
                "from {dots}{} import {}",
                shown(&self.module),
                shown(member)
            ),
            None if self.wildcard => format!("from {dots}{} import *", shown(&self.module)),
            None => format!("{dots}{}", shown(&self.module)),
        }
    }
}

const MAX_RENDERED_RELATIVE_LEVEL: usize = 16;
const MAX_SHOWN_LITERAL_CHARS: usize = 120;
const ELLIPSIS: &str = "...";

pub(crate) fn shown(text: &str) -> Cow<'_, str> {
    if text.chars().count() <= MAX_SHOWN_LITERAL_CHARS {
        return Cow::Borrowed(text);
    }
    let kept = text
        .chars()
        .take(MAX_SHOWN_LITERAL_CHARS - ELLIPSIS.len())
        .collect::<String>();
    Cow::Owned(kept + ELLIPSIS)
}

fn relative_prefix(level: usize) -> String {
    if level <= MAX_RENDERED_RELATIVE_LEVEL {
        ".".repeat(level)
    } else {
        format!("<relative level {level}>")
    }
}

pub(crate) fn import_requests(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut requests = Vec::new();
    for statement in statements(tokens) {
        let statement = match statement {
            [Token::Indent(_), rest @ ..] => rest,
            statement => statement,
        };
        match statement.split_first() {
            Some((Token::Name("import"), rest)) => {
                requests.extend(parse_import(rest).into_iter().map(Ok));
            }
            Some((Token::Name("from"), rest)) => {
                requests.extend(parse_from(rest).into_iter().map(Ok));
            }
            Some(_) | None => {}
        }
    }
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
        .map(absolute)
        .collect()
}

pub(crate) fn from_parts<'t, 'a>(
    rest: &'t [Token<'a>],
) -> Option<(usize, String, &'t [Token<'a>])> {
    let level = rest
        .iter()
        .take_while(|token| **token == Token::Dot)
        .count();
    let (module, used) = dotted_name(&rest[level..]);
    let names = rest[level + used..].strip_prefix(&[Token::Name("import")])?;
    Some((level, module, names))
}

pub(crate) fn imported_names<'a>(names: &[Token<'a>]) -> impl Iterator<Item = (&'a str, &'a str)> {
    names
        .split(|token| *token == Token::Comma)
        .filter_map(|part| {
            let mut words = part.iter().filter_map(|token| token.name());
            let original = words.next()?;
            let bound = match (words.next(), words.next()) {
                (Some("as"), Some(alias)) => alias,
                _ => original,
            };
            Some((original, bound))
        })
}

fn parse_from(rest: &[Token<'_>]) -> Vec<ImportRequest> {
    let Some((level, module, names)) = from_parts(rest) else {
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
    imported_names(names)
        .map(|(member, _)| ImportRequest {
            level,
            module: module.clone(),
            member: Some(member.to_owned()),
            wildcard: false,
        })
        .collect()
}

pub(crate) fn loader_requests(
    loader: Loader,
    callee: &str,
    call: &[Token<'_>],
) -> Vec<Result<ImportRequest, String>> {
    let arguments = call_arguments(call);
    match loader {
        Loader::ImportModule => vec![dynamic_import(callee, &arguments)],
        Loader::BuiltinImport | Loader::ImportlibImport => builtin_import(callee, &arguments),
    }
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

fn literal(argument: Option<&[Token<'_>]>) -> Option<String> {
    string_value(argument?)
}

fn keyword<'t, 'a>(arguments: &[&'t [Token<'a>]], name: &str) -> Option<&'t [Token<'a>]> {
    arguments.iter().find_map(|argument| match argument {
        [Token::Name(keyword), Token::Equals, value @ ..] if *keyword == name => Some(value),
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
            .filter(|argument| !matches!(argument, [Token::Name(_), Token::Equals, ..]))
            .nth(position)
            .copied()
    })
}

fn dynamic_import(callee: &str, arguments: &[&[Token<'_>]]) -> Result<ImportRequest, String> {
    let Some(module) = literal(argument(arguments, 0, "name")) else {
        return Err(format!(
            "dynamic import with a non-literal module: {}",
            shown(callee)
        ));
    };
    if is_absolute_module(&module) {
        return Ok(absolute(module));
    }
    let relative = module.trim_start_matches('.');
    let level = module.len() - relative.len();
    if level > 0 && (relative.is_empty() || is_absolute_module(relative)) {
        let Some(package) = literal(argument(arguments, 1, "package")) else {
            return Err(format!(
                "dynamic relative import {} with a non-literal package: {}",
                shown(&module),
                shown(callee)
            ));
        };
        if let Some(resolved) = relative_to(&package, level, relative) {
            return Ok(absolute(resolved));
        }
    }
    Err(format!(
        "unsupported dynamic import literal: {}",
        shown(&module)
    ))
}

enum FromList {
    Empty,
    Names(Vec<String>),
    Dynamic,
}

fn from_list(argument: Option<&[Token<'_>]>) -> FromList {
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
            item => match string_value(item) {
                Some(name) => names.push(name),
                None => return FromList::Dynamic,
            },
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
        Some([Token::Name(digits)]) => digits.parse().ok().or_else(|| {
            (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
                .then_some(usize::MAX)
        }),
        Some(_) => None,
    }
}

fn builtin_import(callee: &str, arguments: &[&[Token<'_>]]) -> Vec<Result<ImportRequest, String>> {
    let Some(module) = literal(argument(arguments, 0, "name")) else {
        return vec![Err(format!(
            "dynamic import with a non-literal module: {}",
            shown(callee)
        ))];
    };
    let Some(level) = import_level(argument(arguments, 4, "level")) else {
        return vec![Err(format!(
            "dynamic import of {} with a non-literal level: {}",
            shown(&module),
            shown(callee)
        ))];
    };
    if !(is_absolute_module(&module) || (level > 0 && module.is_empty())) {
        return vec![Err(format!(
            "unsupported dynamic import literal: {}",
            shown(&module)
        ))];
    }
    let Some((level, module)) = importing_package(arguments, level, &module) else {
        return vec![Err(format!(
            "dynamic relative import {}{} with globals whose package does not statically resolve: {}",
            relative_prefix(level),
            shown(&module),
            shown(callee)
        ))];
    };
    let module = module.as_str();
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
                    request(Some(&name), false)
                })
            })
            .collect(),
        FromList::Dynamic => vec![
            Ok(request(None, false)),
            Err(format!(
                "dynamic import of {} with a non-literal fromlist: {}",
                shown(module),
                shown(callee)
            )),
        ],
    }
}

fn importing_package(
    arguments: &[&[Token<'_>]],
    level: usize,
    module: &str,
) -> Option<(usize, String)> {
    if level == 0 {
        return Some((level, module.to_owned()));
    }
    match globals_package(argument(arguments, 1, "globals"))? {
        GlobalsPackage::Importer => Some((level, module.to_owned())),
        GlobalsPackage::Named(package) => {
            relative_to(&package, level, module).map(|resolved| (0, resolved))
        }
    }
}

enum GlobalsPackage {
    Importer,
    Named(String),
}

enum DictValue {
    Str(String),
    None,
}

fn globals_package(argument: Option<&[Token<'_>]>) -> Option<GlobalsPackage> {
    let entries = match argument {
        None | Some([Token::Name("None")]) => return Some(GlobalsPackage::Importer),
        Some([Token::Name("globals"), Token::Open(b'('), Token::Close]) => {
            return Some(GlobalsPackage::Importer);
        }
        Some(tokens @ [Token::Open(b'{'), ..]) => dict_entries(tokens)?,
        Some(_) => return None,
    };
    let value = |key: &str| {
        entries
            .iter()
            .rev()
            .find_map(|(name, value)| (*name == key).then_some(value))
    };
    match value("__package__") {
        Some(Some(DictValue::Str(package))) => {
            return Some(GlobalsPackage::Named(package.clone()));
        }
        Some(Some(DictValue::None)) | None => {}
        Some(None) => return None,
    }
    if !matches!(value("__spec__"), None | Some(Some(DictValue::None))) {
        return None;
    }
    let Some(Some(DictValue::Str(name))) = value("__name__") else {
        return None;
    };
    if value("__path__").is_some() {
        return Some(GlobalsPackage::Named(name.clone()));
    }
    let (parent, _) = name.rsplit_once('.')?;
    Some(GlobalsPackage::Named(parent.to_owned()))
}

fn dict_entries(tokens: &[Token<'_>]) -> Option<Vec<(String, Option<DictValue>)>> {
    let (_, inner) = grouped(tokens)?;
    comma_separated(inner)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let colon = top_level_position(entry, Token::Colon)?;
            let key = string_value(&entry[..colon])?;
            let value = match &entry[colon + 1..] {
                [Token::Name("None")] => Some(DictValue::None),
                value => string_value(value).map(DictValue::Str),
            };
            Some((key, value))
        })
        .collect()
}

fn relative_to(package: &str, level: usize, relative: &str) -> Option<String> {
    let mut base = package.split('.').collect::<Vec<_>>();
    if !is_absolute_module(package) || level == 0 || level > base.len() {
        return None;
    }
    base.truncate(base.len() + 1 - level);
    base.extend(relative.split('.').filter(|segment| !segment.is_empty()));
    Some(base.join("."))
}

fn absolute(module: String) -> ImportRequest {
    ImportRequest {
        level: 0,
        module,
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

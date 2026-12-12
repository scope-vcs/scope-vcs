use super::text::without_bom;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoToken<'a> {
    Ident(&'a str),
    Str(GoLiteral<'a>),
    Open,
    Close,
    Dot,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoLiteral<'a> {
    Raw(&'a str),
    Interpreted(&'a str),
}

impl<'a> GoLiteral<'a> {
    fn value(self) -> Result<Cow<'a, str>, &'a str> {
        match self {
            GoLiteral::Raw(text) => Ok(Cow::Borrowed(text)),
            GoLiteral::Interpreted(text) if !text.contains('\\') => Ok(Cow::Borrowed(text)),
            GoLiteral::Interpreted(text) => decode_go_interpreted_string(text)
                .map(Cow::Owned)
                .ok_or(text),
        }
    }
}

pub(crate) fn decode_go_interpreted_string(body: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(body.len());
    let mut characters = body.chars();
    while let Some(character) = characters.next() {
        if matches!(character, '"' | '\n') {
            return None;
        }
        if character != '\\' {
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        let escape = characters.next()?;
        let simple = match escape {
            'a' => Some(0x07),
            'b' => Some(0x08),
            'f' => Some(0x0c),
            'n' => Some(b'\n'),
            'r' => Some(b'\r'),
            't' => Some(b'\t'),
            'v' => Some(0x0b),
            '\\' => Some(b'\\'),
            '"' => Some(b'"'),
            _ => None,
        };
        if let Some(byte) = simple {
            bytes.push(byte);
            continue;
        }
        let (digits, radix) = match escape {
            'x' => (2, 16),
            'u' => (4, 16),
            'U' => (8, 16),
            '0'..='7' => (2, 8),
            _ => return None,
        };
        let mut value = if radix == 8 { escape.to_digit(8)? } else { 0 };
        for _ in 0..digits {
            value = value
                .checked_mul(radix)?
                .checked_add(characters.next()?.to_digit(radix)?)?;
        }
        match escape {
            'u' | 'U' => {
                bytes.extend_from_slice(char::from_u32(value)?.encode_utf8(&mut [0; 4]).as_bytes())
            }
            _ => bytes.push(u8::try_from(value).ok()?),
        }
    }
    String::from_utf8(bytes).ok()
}

struct GoLexer<'a> {
    source: &'a str,
    index: usize,
}

impl<'a> GoLexer<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source: without_bom(source),
            index: 0,
        }
    }
}

impl<'a> Iterator for GoLexer<'a> {
    type Item = GoToken<'a>;

    fn next(&mut self) -> Option<GoToken<'a>> {
        let bytes = self.source.as_bytes();
        loop {
            let byte = *bytes.get(self.index)?;
            let start = self.index;
            self.index += 1;
            match byte {
                b'/' if bytes.get(self.index) == Some(&b'/') => {
                    self.index = find_from(bytes, self.index, b"\n").unwrap_or(bytes.len());
                }
                b'/' if bytes.get(self.index) == Some(&b'*') => {
                    self.index =
                        find_from(bytes, self.index + 1, b"*/").map_or(bytes.len(), |end| end + 2);
                }
                b'"' | b'\'' => {
                    let end = quoted_end(bytes, self.index, byte);
                    self.index = (end + 1).min(bytes.len());
                    if byte == b'"' {
                        return Some(GoToken::Str(GoLiteral::Interpreted(
                            &self.source[start + 1..end],
                        )));
                    }
                    return Some(GoToken::Other);
                }
                b'`' => {
                    let end = find_from(bytes, self.index, b"`").unwrap_or(bytes.len());
                    self.index = (end + 1).min(bytes.len());
                    return Some(GoToken::Str(GoLiteral::Raw(&self.source[start + 1..end])));
                }
                b'(' => return Some(GoToken::Open),
                b')' => return Some(GoToken::Close),
                b'.' => return Some(GoToken::Dot),
                _ if byte.is_ascii_whitespace() => {}
                _ if byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80 => {
                    while bytes.get(self.index).is_some_and(|next| {
                        next.is_ascii_alphanumeric() || *next == b'_' || *next >= 0x80
                    }) {
                        self.index += 1;
                    }
                    return Some(GoToken::Ident(&self.source[start..self.index]));
                }
                _ => return Some(GoToken::Other),
            }
        }
    }
}

fn find_from(bytes: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(start..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| start + offset)
}

fn quoted_end(bytes: &[u8], mut index: usize, quote: u8) -> usize {
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\' {
            index += 2;
        } else if byte == quote || byte == b'\n' {
            return index;
        } else {
            index += 1;
        }
    }
    bytes.len()
}

pub(crate) fn go_package_name(source: &str) -> Option<&str> {
    let mut tokens = GoLexer::new(source);
    match (tokens.next(), tokens.next()) {
        (Some(GoToken::Ident("package")), Some(GoToken::Ident(name))) => Some(name),
        _ => None,
    }
}

pub(crate) fn go_imports(source: &str) -> Vec<Result<Cow<'_, str>, &str>> {
    let mut tokens = GoLexer::new(source);
    let mut imports = Vec::new();
    while let Some(token) = tokens.next() {
        match token {
            GoToken::Ident("import") => match tokens.next() {
                Some(GoToken::Open) => {
                    for token in tokens.by_ref() {
                        match token {
                            GoToken::Close => break,
                            GoToken::Str(path) => imports.push(path.value()),
                            GoToken::Ident(_) | GoToken::Open | GoToken::Dot | GoToken::Other => {}
                        }
                    }
                }
                Some(GoToken::Str(path)) => imports.push(path.value()),
                Some(GoToken::Ident(_) | GoToken::Dot) => {
                    if let Some(GoToken::Str(path)) = tokens.next() {
                        imports.push(path.value());
                    }
                }
                Some(GoToken::Close | GoToken::Other) | None => {}
            },
            GoToken::Ident("func" | "type" | "var" | "const") => break,
            GoToken::Ident(_)
            | GoToken::Str(_)
            | GoToken::Open
            | GoToken::Close
            | GoToken::Dot
            | GoToken::Other => {}
        }
    }
    imports
}

pub(crate) fn go_line_start_comments(source: &str) -> Vec<&str> {
    let source = without_bom(source);
    let bytes = source.as_bytes();
    let mut comments = Vec::new();
    let mut index = 0;
    let mut line_start = true;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                let end = find_from(bytes, index, b"\n").unwrap_or(bytes.len());
                if line_start {
                    comments.push(source[index..end].trim_end());
                }
                index = end;
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index = find_from(bytes, index + 2, b"*/").map_or(bytes.len(), |end| end + 2);
                line_start = false;
            }
            b'"' | b'\'' => {
                let end = quoted_end(bytes, index + 1, byte);
                index = if bytes.get(end) == Some(&byte) {
                    end + 1
                } else {
                    end
                };
                line_start = false;
            }
            b'`' => {
                index = find_from(bytes, index + 1, b"`").map_or(bytes.len(), |end| end + 1);
                line_start = false;
            }
            b'\n' => {
                line_start = true;
                index += 1;
            }
            b' ' | b'\t' | b'\r' => index += 1,
            _ => {
                line_start = false;
                index += 1;
            }
        }
    }
    comments
}

pub(crate) fn go_build_ignored(source: &str) -> bool {
    let mut go_build = None;
    let mut plus_build_ignored = false;
    let mut in_block = false;
    for line in without_bom(source).lines() {
        let mut line = line.trim();
        if in_block {
            let Some(end) = line.find("*/") else {
                continue;
            };
            in_block = false;
            line = line[end + 2..].trim();
        }
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix("/*") {
            in_block = !comment.contains("*/");
            continue;
        }
        let Some(comment) = line.strip_prefix("//") else {
            break;
        };
        if let Some(expression) = constraint(comment, "go:build") {
            go_build.get_or_insert(expression);
        } else if let Some(expression) = constraint(comment.trim_start(), "+build") {
            plus_build_ignored |= expression == "ignore";
        }
    }
    go_build.map_or(plus_build_ignored, |expression| expression == "ignore")
}

fn constraint<'a>(comment: &'a str, directive: &str) -> Option<&'a str> {
    let rest = comment.strip_prefix(directive)?;
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| rest.trim())
}

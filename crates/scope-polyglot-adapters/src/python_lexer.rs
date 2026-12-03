use crate::text::without_bom;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Name(&'a str),
    Str { value: &'a str, formatted: bool },
    Dot,
    Comma,
    Colon,
    Semicolon,
    Star,
    Equals,
    PlusEquals,
    Open(u8),
    Close,
    Newline,
    Indent(usize),
    Other,
}

impl<'a> Token<'a> {
    pub(crate) fn name(self) -> Option<&'a str> {
        match self {
            Self::Name(name) => Some(name),
            Self::Str { .. }
            | Self::Dot
            | Self::Comma
            | Self::Colon
            | Self::Semicolon
            | Self::Star
            | Self::Equals
            | Self::PlusEquals
            | Self::Open(_)
            | Self::Close
            | Self::Newline
            | Self::Indent(_)
            | Self::Other => None,
        }
    }
}

const STRING_PREFIXES: &[&str] = &["b", "br", "f", "fr", "r", "rb", "rf", "rt", "t", "tr", "u"];

pub(crate) fn tokenize(source: &str) -> Vec<Token<'_>> {
    let source = without_bom(source);
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut depth = 0_usize;
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b' ' | b'\t' | b'\r' | b'\x0c' => {
                let line_start = tokens.last().is_none_or(|last| *last == Token::Newline);
                let indentation = matches!(byte, b' ' | b'\t');
                if indentation
                    && depth == 0
                    && line_start
                    && (index == 0 || bytes[index - 1] == b'\n')
                {
                    let (width, length) = indentation_width(&bytes[index..]);
                    tokens.push(Token::Indent(width));
                    index += length;
                } else {
                    index += 1;
                }
            }
            b'#' => index = line_end(bytes, index),
            b'\\' => index += continuation_length(bytes, index),
            b'\n' => {
                if depth == 0 && tokens.last().is_some_and(|last| *last != Token::Newline) {
                    tokens.push(Token::Newline);
                }
                index += 1;
            }
            b'"' | b'\'' => {
                let (end, value) = read_string(source, index);
                tokens.push(Token::Str {
                    value,
                    formatted: false,
                });
                index = end;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                tokens.push(Token::Open(byte));
                index += 1;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                tokens.push(Token::Close);
                index += 1;
            }
            _ if is_identifier_byte(byte) => {
                let start = index;
                while bytes.get(index).copied().is_some_and(is_identifier_byte) {
                    index += 1;
                }
                let word = &source[start..index];
                let quoted = matches!(bytes.get(index), Some(b'"' | b'\''));
                if quoted && STRING_PREFIXES.contains(&word.to_ascii_lowercase().as_str()) {
                    let (end, value) = read_string(source, index);
                    let formatted = word.contains(['f', 'F', 't', 'T']);
                    tokens.push(Token::Str { value, formatted });
                    index = end;
                } else {
                    tokens.push(Token::Name(word));
                }
            }
            _ => {
                let (token, length) = operator(&bytes[index..]);
                tokens.push(token);
                index += length;
            }
        }
    }
    tokens
}

fn operator(bytes: &[u8]) -> (Token<'static>, usize) {
    match bytes {
        [b'+', b'=', ..] => (Token::PlusEquals, 2),
        [b'=', b'=', ..] => (Token::Other, 2),
        [b'=', ..] => (Token::Equals, 1),
        [first @ (b'*' | b'/' | b'<' | b'>'), second, b'=', ..] if first == second => {
            (Token::Other, 3)
        }
        [
            b':' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'@' | b'<' | b'>' | b'!',
            b'=',
            ..,
        ] => (Token::Other, 2),
        [byte, ..] => (punctuation(*byte), 1),
        [] => (Token::Other, 1),
    }
}

fn punctuation(byte: u8) -> Token<'static> {
    match byte {
        b'.' => Token::Dot,
        b',' => Token::Comma,
        b':' => Token::Colon,
        b';' => Token::Semicolon,
        b'*' => Token::Star,
        _ => Token::Other,
    }
}

fn indentation_width(bytes: &[u8]) -> (usize, usize) {
    let mut width = 0;
    let mut length = 0;
    for byte in bytes {
        match byte {
            b' ' => width += 1,
            b'\t' => width = (width / 8 + 1) * 8,
            _ => break,
        }
        length += 1;
    }
    (width, length)
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn line_end(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(bytes.len(), |offset| start + offset)
}

fn continuation_length(bytes: &[u8], index: usize) -> usize {
    match (bytes.get(index + 1), bytes.get(index + 2)) {
        (Some(b'\n'), _) => 2,
        (Some(b'\r'), Some(b'\n')) => 3,
        _ => 1,
    }
}

fn read_string(source: &str, start: usize) -> (usize, &str) {
    let bytes = source.as_bytes();
    let quote = bytes[start];
    let triple = bytes.get(start + 1) == Some(&quote) && bytes.get(start + 2) == Some(&quote);
    let opening = if triple { 3 } else { 1 };
    let mut index = start + opening;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\' {
            index += 2;
        } else if triple && bytes[index..].starts_with(&[quote, quote, quote]) {
            return (index + 3, &source[start + opening..index]);
        } else if !triple && byte == quote {
            return (index + 1, &source[start + opening..index]);
        } else if !triple && byte == b'\n' {
            return (index, &source[start + opening..index]);
        } else {
            index += 1;
        }
    }
    (
        bytes.len(),
        source.get(start + opening..).unwrap_or_default(),
    )
}

use super::{
    python_strings::{Encoding, Literal},
    text::without_bom,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Name(&'a str),
    Str(Literal<'a>),
    Dot,
    Comma,
    Colon,
    Semicolon,
    Star,
    Equals,
    PlusEquals,
    Walrus,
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
            Self::Str(_)
            | Self::Dot
            | Self::Comma
            | Self::Colon
            | Self::Semicolon
            | Self::Star
            | Self::Equals
            | Self::PlusEquals
            | Self::Walrus
            | Self::Open(_)
            | Self::Close
            | Self::Newline
            | Self::Indent(_)
            | Self::Other => None,
        }
    }
}

const STRING_PREFIXES: &[&str] = &["b", "br", "f", "fr", "r", "rb", "rf", "rt", "t", "tr", "u"];

const MAX_FORMATTED_NESTING: usize = 64;
const MAX_BRACKETS_PYTHON_ACCEPTS: usize = 200;

pub(crate) const NESTING_EXCEEDED: &str = "Python nesting exceeds 64 f-string levels or 200 brackets; the rest of the file was not analyzed";

pub(crate) fn tokenize(source: &str) -> Vec<Token<'_>> {
    tokenize_checked(source).unwrap_or_else(|tokens| tokens)
}

pub(crate) fn tokenize_checked(source: &str) -> Result<Vec<Token<'_>>, Vec<Token<'_>>> {
    let mut tokens = Vec::new();
    let mut nesting = Nesting::default();
    tokenize_into(
        without_bom(source),
        Layout::Lines,
        &mut tokens,
        &mut nesting,
    );
    if nesting.exceeded {
        Err(tokens)
    } else {
        Ok(tokens)
    }
}

#[derive(Default)]
struct Nesting {
    depth: usize,
    brackets: usize,
    exceeded: bool,
}

impl Nesting {
    fn enter(&mut self) -> bool {
        if self.exceeded || self.depth >= MAX_FORMATTED_NESTING {
            self.exceeded = true;
            return false;
        }
        self.depth += 1;
        true
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Lines,
    Inline,
}

fn tokenize_into<'a>(
    source: &'a str,
    layout: Layout,
    tokens: &mut Vec<Token<'a>>,
    nesting: &mut Nesting,
) {
    let bytes = source.as_bytes();
    let mut depth = 0_usize;
    let mut index = 0;
    while !nesting.exceeded
        && let Some(&byte) = bytes.get(index)
    {
        match byte {
            b' ' | b'\t' | b'\r' | b'\x0c' => {
                let line_start = tokens.last().is_none_or(|last| *last == Token::Newline);
                let indentation = matches!(byte, b' ' | b'\t');
                if indentation
                    && layout == Layout::Lines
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
                if layout == Layout::Lines
                    && depth == 0
                    && tokens.last().is_some_and(|last| *last != Token::Newline)
                {
                    tokens.push(Token::Newline);
                }
                index += 1;
            }
            b'"' | b'\'' => {
                let (end, body) = read_string(source, index);
                tokens.push(Token::Str(Literal {
                    body,
                    encoding: Encoding::Text,
                }));
                index = end;
            }
            b'(' | b'[' | b'{' => {
                if nesting.brackets + depth == MAX_BRACKETS_PYTHON_ACCEPTS {
                    nesting.exceeded = true;
                    return;
                }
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
                    index = if word.contains(['f', 'F', 't', 'T']) {
                        nesting.brackets += depth;
                        let end = formatted_string(source, index, is_raw(word), tokens, nesting);
                        nesting.brackets -= depth;
                        end
                    } else {
                        let (end, body) = read_string(source, index);
                        tokens.push(Token::Str(Literal {
                            body,
                            encoding: encoding(word),
                        }));
                        end
                    };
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
}

fn operator(bytes: &[u8]) -> (Token<'static>, usize) {
    match bytes {
        [b'+', b'=', ..] => (Token::PlusEquals, 2),
        [b':', b'=', ..] => (Token::Walrus, 2),
        [b'=', b'=', ..] => (Token::Other, 2),
        [b'=', ..] => (Token::Equals, 1),
        [first @ (b'*' | b'/' | b'<' | b'>'), second, b'=', ..] if first == second => {
            (Token::Other, 3)
        }
        [
            b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'@' | b'<' | b'>' | b'!',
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

fn formatted_string<'a>(
    source: &'a str,
    start: usize,
    raw: bool,
    tokens: &mut Vec<Token<'a>>,
    nesting: &mut Nesting,
) -> usize {
    let mut fields = Vec::new();
    let end = scan_formatted(source, start, raw, &mut fields, nesting);
    tokens.push(Token::Other);
    if nesting.exceeded || !nesting.enter() {
        return source.len();
    }
    for (from, to) in fields {
        tokenize_into(&source[from..to], Layout::Inline, tokens, nesting);
        tokens.push(Token::Other);
    }
    nesting.leave();
    end
}

fn encoding(prefix: &str) -> Encoding {
    if prefix.contains(['b', 'B']) {
        Encoding::Bytes
    } else if is_raw(prefix) {
        Encoding::Raw
    } else {
        Encoding::Text
    }
}

fn is_raw(prefix: &str) -> bool {
    prefix.contains(['r', 'R'])
}

fn scan_formatted(
    source: &str,
    start: usize,
    raw: bool,
    fields: &mut Vec<(usize, usize)>,
    nesting: &mut Nesting,
) -> usize {
    let bytes = source.as_bytes();
    let quote = bytes[start];
    let triple = bytes.get(start + 1) == Some(&quote) && bytes.get(start + 2) == Some(&quote);
    let mut index = start + if triple { 3 } else { 1 };
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'\\' => index += formatted_escape_length(bytes, index, raw),
            b'{' | b'}' if bytes.get(index + 1) == Some(&byte) => index += 2,
            b'{' => index = replacement_field(source, index + 1, fields, nesting),
            _ if triple && bytes[index..].starts_with(&[quote, quote, quote]) => return index + 3,
            _ if !triple && byte == quote => return index + 1,
            b'\n' if !triple => return index,
            _ => index += 1,
        }
    }
    bytes.len()
}

fn formatted_escape_length(bytes: &[u8], index: usize, raw: bool) -> usize {
    match bytes.get(index + 1) {
        Some(b'{' | b'}') => 1,
        Some(b'N') if !raw && bytes.get(index + 2) == Some(&b'{') => bytes[index + 3..]
            .iter()
            .position(|byte| matches!(byte, b'}' | b'\n' | b'"' | b'\''))
            .map_or(bytes.len() - index, |offset| {
                offset + 3 + usize::from(bytes[index + 3 + offset] == b'}')
            }),
        _ => 2,
    }
}

fn replacement_field(
    source: &str,
    start: usize,
    fields: &mut Vec<(usize, usize)>,
    nesting: &mut Nesting,
) -> usize {
    if !nesting.enter() {
        return source.len();
    }
    let end = replacement_field_body(source, start, fields, nesting);
    nesting.leave();
    end
}

fn replacement_field_body(
    source: &str,
    start: usize,
    fields: &mut Vec<(usize, usize)>,
    nesting: &mut Nesting,
) -> usize {
    let bytes = source.as_bytes();
    let mut depth = 0_usize;
    let mut index = start;
    let mut word = start;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'"' | b'\'' => {
                let prefix = source[word..index].to_ascii_lowercase();
                let formatted =
                    STRING_PREFIXES.contains(&prefix.as_str()) && prefix.contains(['f', 't']);
                index = if formatted {
                    scan_formatted(source, index, is_raw(&prefix), &mut Vec::new(), nesting)
                } else {
                    read_string(source, index).0
                };
                continue;
            }
            b'#' => {
                index = line_end(bytes, index);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'}' if depth > 0 => depth -= 1,
            b'}' => {
                fields.push((start, expression_end(bytes, start, index)));
                return index + 1;
            }
            b'!' if depth == 0 && bytes.get(index + 1) != Some(&b'=') => {
                fields.push((start, expression_end(bytes, start, index)));
                return format_spec(source, index + 1, fields, nesting);
            }
            b':' if depth == 0 => {
                fields.push((start, expression_end(bytes, start, index)));
                return format_spec(source, index + 1, fields, nesting);
            }
            _ => {}
        }
        index += 1;
        if !is_identifier_byte(byte) {
            word = index;
        }
    }
    fields.push((start, bytes.len()));
    bytes.len()
}

fn format_spec(
    source: &str,
    start: usize,
    fields: &mut Vec<(usize, usize)>,
    nesting: &mut Nesting,
) -> usize {
    let bytes = source.as_bytes();
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'{' => index = replacement_field(source, index + 1, fields, nesting),
            b'}' => return index + 1,
            b'"' | b'\'' | b'\n' => return index,
            _ => index += 1,
        }
    }
    bytes.len()
}

fn expression_end(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut end = end;
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let debug = end > start
        && bytes[end - 1] == b'='
        && !matches!(
            bytes.get(end.wrapping_sub(2)),
            Some(b'=' | b'!' | b'<' | b'>')
        );
    if debug { end - 1 } else { end }
}

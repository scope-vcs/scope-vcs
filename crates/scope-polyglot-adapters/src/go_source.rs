#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoToken<'a> {
    Ident(&'a str),
    Str(&'a str),
    Open,
    Close,
    Dot,
    Other,
}

struct GoLexer<'a> {
    source: &'a str,
    index: usize,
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
                        return Some(GoToken::Str(&self.source[start + 1..end]));
                    }
                    return Some(GoToken::Other);
                }
                b'`' => {
                    let end = find_from(bytes, self.index, b"`").unwrap_or(bytes.len());
                    self.index = (end + 1).min(bytes.len());
                    return Some(GoToken::Str(&self.source[start + 1..end]));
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
    let mut tokens = GoLexer { source, index: 0 };
    match (tokens.next(), tokens.next()) {
        (Some(GoToken::Ident("package")), Some(GoToken::Ident(name))) => Some(name),
        _ => None,
    }
}

pub(crate) fn go_imports(source: &str) -> Vec<&str> {
    let mut tokens = GoLexer { source, index: 0 };
    let mut imports = Vec::new();
    while let Some(token) = tokens.next() {
        match token {
            GoToken::Ident("import") => match tokens.next() {
                Some(GoToken::Open) => {
                    for token in tokens.by_ref() {
                        match token {
                            GoToken::Close => break,
                            GoToken::Str(path) => imports.push(path),
                            GoToken::Ident(_) | GoToken::Open | GoToken::Dot | GoToken::Other => {}
                        }
                    }
                }
                Some(GoToken::Str(path)) => imports.push(path),
                Some(GoToken::Ident(_) | GoToken::Dot) => {
                    if let Some(GoToken::Str(path)) = tokens.next() {
                        imports.push(path);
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

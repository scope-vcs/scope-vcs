use std::collections::BTreeMap;

pub(crate) type Table = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    String(String),
    Boolean(bool),
    Other,
    Array(Vec<Value>),
    Table(Table),
}

impl Value {
    pub(crate) fn as_str(&self) -> Option<&str> {
        if let Self::String(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        if let Self::Boolean(value) = self {
            Some(*value)
        } else {
            None
        }
    }

    pub(crate) fn as_table(&self) -> Option<&Table> {
        if let Self::Table(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Value]> {
        if let Self::Array(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

pub(crate) fn parse(source: &str) -> Result<Table, String> {
    let mut parser = Parser {
        chars: source.chars().collect(),
        position: 0,
    };
    parser.document().map_err(|reason| {
        let line = parser.chars[..parser.position.min(parser.chars.len())]
            .iter()
            .filter(|character| **character == '\n')
            .count()
            + 1;
        format!("invalid TOML at line {line}: {reason}")
    })
}

struct Parser {
    chars: Vec<char>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn starts_with(&self, expected: &str) -> bool {
        expected
            .chars()
            .enumerate()
            .all(|(offset, character)| self.chars.get(self.position + offset) == Some(&character))
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        if self.peek() == Some(expected) {
            self.position += 1;
            Ok(())
        } else {
            Err(format!("expected {expected:?}"))
        }
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.position += 1;
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some('#') {
            while !matches!(self.peek(), None | Some('\n')) {
                self.position += 1;
            }
        }
    }

    fn skip_blank(&mut self) {
        loop {
            self.skip_spaces();
            self.skip_comment();
            if matches!(self.peek(), Some('\n' | '\r')) {
                self.position += 1;
            } else {
                return;
            }
        }
    }

    fn end_of_line(&mut self) -> Result<(), String> {
        self.skip_spaces();
        self.skip_comment();
        if self.peek() == Some('\r') {
            self.position += 1;
        }
        match self.peek() {
            None => Ok(()),
            Some('\n') => {
                self.position += 1;
                Ok(())
            }
            Some(character) => Err(format!("unexpected {character:?} after value")),
        }
    }

    fn document(&mut self) -> Result<Table, String> {
        let mut root = Table::new();
        let mut current: Vec<String> = Vec::new();
        loop {
            self.skip_blank();
            let Some(character) = self.peek() else {
                return Ok(root);
            };
            if character == '[' {
                current = self.header(&mut root)?;
            } else {
                self.assignment(&mut root, &current)?;
            }
            self.end_of_line()?;
        }
    }

    fn header(&mut self, root: &mut Table) -> Result<Vec<String>, String> {
        self.expect('[')?;
        let array = self.peek() == Some('[');
        if array {
            self.position += 1;
        }
        self.skip_spaces();
        let key = self.dotted_key()?;
        self.skip_spaces();
        self.expect(']')?;
        if !array {
            table_at(root, &key)?;
            return Ok(key);
        }
        self.expect(']')?;
        let Some((last, parents)) = key.split_last() else {
            return Err("empty table header".into());
        };
        let parent = table_at(root, parents)?;
        let entry = parent
            .entry(last.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Value::Array(items) = entry else {
            return Err(format!("{last} is not an array of tables"));
        };
        items.push(Value::Table(Table::new()));
        Ok(key)
    }

    fn dotted_key(&mut self) -> Result<Vec<String>, String> {
        let mut keys = vec![self.key()?];
        loop {
            self.skip_spaces();
            if self.peek() != Some('.') {
                return Ok(keys);
            }
            self.position += 1;
            self.skip_spaces();
            keys.push(self.key()?);
        }
    }

    fn key(&mut self) -> Result<String, String> {
        match self.peek() {
            Some(quote @ ('"' | '\'')) => self.string(quote),
            Some(_) | None => {
                let start = self.position;
                while self.peek().is_some_and(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                }) {
                    self.position += 1;
                }
                if start == self.position {
                    return Err("expected a key".into());
                }
                Ok(self.chars[start..self.position].iter().collect())
            }
        }
    }

    fn value(&mut self) -> Result<Value, String> {
        match self.peek() {
            Some(quote @ ('"' | '\'')) => self.string(quote).map(Value::String),
            Some('[') => {
                let mut items = Vec::new();
                self.collection(']', "array", |parser| {
                    items.push(parser.value()?);
                    Ok(())
                })?;
                Ok(Value::Array(items))
            }
            Some('{') => {
                let mut table = Table::new();
                self.collection('}', "inline table", |parser| {
                    parser.assignment(&mut table, &[])
                })?;
                Ok(Value::Table(table))
            }
            Some(_) if self.starts_with("true") => {
                self.position += 4;
                Ok(Value::Boolean(true))
            }
            Some(_) if self.starts_with("false") => {
                self.position += 5;
                Ok(Value::Boolean(false))
            }
            Some(_) | None => {
                let start = self.position;
                while !matches!(
                    self.peek(),
                    None | Some(',' | ']' | '}' | '\n' | '\r' | '#')
                ) {
                    self.position += 1;
                }
                if self.chars[start..self.position]
                    .iter()
                    .all(|ch| ch.is_whitespace())
                {
                    return Err("expected a value".into());
                }
                Ok(Value::Other)
            }
        }
    }

    fn assignment(&mut self, root: &mut Table, current: &[String]) -> Result<(), String> {
        let key = self.dotted_key()?;
        self.expect('=')?;
        self.skip_spaces();
        let value = self.value()?;
        let Some((last, parents)) = key.split_last() else {
            return Err("empty key".into());
        };
        let table = table_at(table_at(root, current)?, parents)?;
        if table.insert(last.clone(), value).is_some() {
            return Err(format!("duplicate key {last}"));
        }
        Ok(())
    }

    fn collection(
        &mut self,
        end: char,
        label: &str,
        mut read_item: impl FnMut(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.position += 1;
        self.skip_blank();
        while self.peek() != Some(end) {
            read_item(self)?;
            self.skip_blank();
            if self.peek() == Some(end) {
                break;
            }
            if self.peek() != Some(',') {
                return Err(format!("expected ',' or '{end}' in {label}"));
            }
            self.position += 1;
            self.skip_blank();
        }
        self.position += 1;
        Ok(())
    }

    fn string(&mut self, quote: char) -> Result<String, String> {
        let multiline = self.chars[self.position..].starts_with(&[quote; 3]);
        self.position += if multiline { 3 } else { 1 };
        if multiline {
            if self.starts_with("\r\n") {
                self.position += 2;
            } else if self.peek() == Some('\n') {
                self.position += 1;
            }
        }
        let mut text = String::new();
        loop {
            let character = self.next_char()?;
            if character == quote {
                if !multiline {
                    return Ok(text);
                }
                if self.chars[self.position..].starts_with(&[quote; 2]) {
                    self.position += 2;
                    for _ in 0..2 {
                        if self.peek() == Some(quote) {
                            text.push(quote);
                            self.position += 1;
                        }
                    }
                    return Ok(text);
                }
            }
            match character {
                '\n' if !multiline => return Err("unterminated string".into()),
                '\\' if quote == '"' => {
                    let start = self.position;
                    while multiline && matches!(self.peek(), Some(' ' | '\t' | '\r' | '\n')) {
                        self.position += 1;
                    }
                    if self.position == start {
                        text.push(self.escape()?);
                    }
                }
                _ => text.push(character),
            }
        }
    }

    fn next_char(&mut self) -> Result<char, String> {
        let character = self.peek().ok_or("unterminated string")?;
        self.position += 1;
        Ok(character)
    }

    fn escape(&mut self) -> Result<char, String> {
        let hex_digits = match self.next_char()? {
            'b' => return Ok('\u{8}'),
            't' => return Ok('\t'),
            'n' => return Ok('\n'),
            'f' => return Ok('\u{c}'),
            'r' => return Ok('\r'),
            'e' => return Ok('\u{1b}'),
            '"' => return Ok('"'),
            '\\' => return Ok('\\'),
            'x' => 2,
            'u' => 4,
            'U' => 8,
            other => return Err(format!("invalid escape \\{other}")),
        };
        let mut code = 0_u32;
        for _ in 0..hex_digits {
            let digit = self
                .next_char()?
                .to_digit(16)
                .ok_or("invalid unicode escape")?;
            code = code * 16 + digit;
        }
        char::from_u32(code).ok_or_else(|| "invalid unicode scalar".into())
    }
}

fn table_at<'a>(root: &'a mut Table, path: &[String]) -> Result<&'a mut Table, String> {
    let mut table = root;
    for key in path {
        let value = table
            .entry(key.clone())
            .or_insert_with(|| Value::Table(Table::new()));
        table = match value {
            Value::Table(next) => next,
            Value::Array(items) => {
                let Some(Value::Table(next)) = items.last_mut() else {
                    return Err(format!("{key} is not a table"));
                };
                next
            }
            Value::String(_) | Value::Boolean(_) | Value::Other => {
                return Err(format!("{key} is not a table"));
            }
        };
    }
    Ok(table)
}

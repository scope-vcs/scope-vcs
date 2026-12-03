use std::collections::BTreeMap;

pub(crate) type Table = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    String(String),
    Boolean(bool),
    Other(String),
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
                let key = self.dotted_key()?;
                self.skip_spaces();
                self.expect('=')?;
                self.skip_spaces();
                let value = self.value()?;
                insert(table_at(&mut root, &current)?, &key, value)?;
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
            Some('"') => self.basic_string(),
            Some('\'') => self.literal_string(),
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
            Some('"') => self.basic_string().map(Value::String),
            Some('\'') => self.literal_string().map(Value::String),
            Some('[') => self.array(),
            Some('{') => self.inline_table(),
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
                let raw: String = self.chars[start..self.position].iter().collect();
                let raw = raw.trim_end();
                if raw.is_empty() {
                    return Err("expected a value".into());
                }
                Ok(Value::Other(raw.to_owned()))
            }
        }
    }

    fn array(&mut self) -> Result<Value, String> {
        self.expect('[')?;
        let mut items = Vec::new();
        loop {
            self.skip_blank();
            if self.peek() == Some(']') {
                self.position += 1;
                return Ok(Value::Array(items));
            }
            items.push(self.value()?);
            self.skip_blank();
            match self.peek() {
                Some(',') => self.position += 1,
                Some(']') => {}
                Some(_) | None => return Err("expected ',' or ']' in array".into()),
            }
        }
    }

    fn inline_table(&mut self) -> Result<Value, String> {
        self.expect('{')?;
        let mut table = Table::new();
        loop {
            self.skip_blank();
            if self.peek() == Some('}') {
                self.position += 1;
                return Ok(Value::Table(table));
            }
            let key = self.dotted_key()?;
            self.skip_spaces();
            self.expect('=')?;
            self.skip_spaces();
            let value = self.value()?;
            insert(&mut table, &key, value)?;
            self.skip_blank();
            match self.peek() {
                Some(',') => self.position += 1,
                Some('}') => {}
                Some(_) | None => return Err("expected ',' or '}' in inline table".into()),
            }
        }
    }

    fn literal_string(&mut self) -> Result<String, String> {
        if self.starts_with("'''") {
            self.position += 3;
            self.skip_leading_newline();
            return self.multiline_end('\'', |parser, text| {
                text.push(parser.next_char()?);
                Ok(())
            });
        }
        self.expect('\'')?;
        let mut text = String::new();
        loop {
            match self.next_char()? {
                '\'' => return Ok(text),
                '\n' => return Err("unterminated string".into()),
                character => text.push(character),
            }
        }
    }

    fn basic_string(&mut self) -> Result<String, String> {
        if self.starts_with("\"\"\"") {
            self.position += 3;
            self.skip_leading_newline();
            return self.multiline_end('"', |parser, text| {
                let character = parser.next_char()?;
                if character != '\\' {
                    text.push(character);
                    return Ok(());
                }
                if matches!(parser.peek(), Some(' ' | '\t' | '\r' | '\n')) {
                    while matches!(parser.peek(), Some(' ' | '\t' | '\r' | '\n')) {
                        parser.position += 1;
                    }
                    return Ok(());
                }
                text.push(parser.escape()?);
                Ok(())
            });
        }
        self.expect('"')?;
        let mut text = String::new();
        loop {
            match self.next_char()? {
                '"' => return Ok(text),
                '\\' => text.push(self.escape()?),
                '\n' => return Err("unterminated string".into()),
                character => text.push(character),
            }
        }
    }

    fn skip_leading_newline(&mut self) {
        if self.starts_with("\r\n") {
            self.position += 2;
        } else if self.peek() == Some('\n') {
            self.position += 1;
        }
    }

    fn multiline_end(
        &mut self,
        quote: char,
        mut push: impl FnMut(&mut Self, &mut String) -> Result<(), String>,
    ) -> Result<String, String> {
        let mut text = String::new();
        loop {
            let quotes = self.chars[self.position..]
                .iter()
                .take_while(|character| **character == quote)
                .count();
            if quotes >= 3 {
                let extra = (quotes - 3).min(2);
                text.extend(std::iter::repeat_n(quote, extra));
                self.position += 3 + extra;
                return Ok(text);
            }
            push(self, &mut text)?;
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
            Value::String(_) | Value::Boolean(_) | Value::Other(_) => {
                return Err(format!("{key} is not a table"));
            }
        };
    }
    Ok(table)
}

fn insert(table: &mut Table, key: &[String], value: Value) -> Result<(), String> {
    let Some((last, parents)) = key.split_last() else {
        return Err("empty key".into());
    };
    let table = table_at(table, parents)?;
    if table.insert(last.clone(), value).is_some() {
        return Err(format!("duplicate key {last}"));
    }
    Ok(())
}

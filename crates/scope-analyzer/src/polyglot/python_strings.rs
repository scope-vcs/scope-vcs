use super::python_lexer::Token;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Text,
    Raw,
    Bytes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Literal<'a> {
    pub(crate) body: &'a str,
    pub(crate) encoding: Encoding,
}

impl Literal<'_> {
    fn decode_into(self, decoded: &mut String) -> Option<()> {
        match self.encoding {
            Encoding::Bytes => None,
            Encoding::Raw => {
                decoded.push_str(self.body);
                Some(())
            }
            Encoding::Text => unescape(self.body, decoded),
        }
    }
}

pub(crate) fn string_value(tokens: &[Token<'_>]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let mut decoded = String::new();
    for token in tokens {
        let Token::Str(literal) = token else {
            return None;
        };
        literal.decode_into(&mut decoded)?;
    }
    Some(decoded)
}

fn unescape(body: &str, decoded: &mut String) -> Option<()> {
    let mut characters = body.chars().peekable();
    while let Some(character) = characters.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        let escaped = characters.next()?;
        let simple = match escaped {
            '\n' => None,
            '\r' => {
                characters.next_if_eq(&'\n');
                None
            }
            '\\' | '\'' | '"' => Some(escaped),
            'a' => Some('\x07'),
            'b' => Some('\x08'),
            'f' => Some('\x0c'),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'v' => Some('\x0b'),
            '0'..='7' => {
                let mut value = escaped.to_digit(8)?;
                for _ in 0..2 {
                    let Some(digit) = characters.peek().and_then(|next| next.to_digit(8)) else {
                        break;
                    };
                    value = value * 8 + digit;
                    characters.next();
                }
                Some(char::from_u32(value)?)
            }
            'x' => Some(hexadecimal(&mut characters, 2)?),
            'u' => Some(hexadecimal(&mut characters, 4)?),
            'U' => Some(hexadecimal(&mut characters, 8)?),
            _ => return None,
        };
        decoded.extend(simple);
    }
    Some(())
}

fn hexadecimal(characters: &mut impl Iterator<Item = char>, digits: usize) -> Option<char> {
    let mut value = 0_u32;
    for _ in 0..digits {
        value = value * 16 + characters.next()?.to_digit(16)?;
    }
    char::from_u32(value)
}

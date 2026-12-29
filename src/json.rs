//! Reads and writes the little JSON that Bytewatch needs.

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Self>),
    Object(Vec<(String, Self)>),
}

impl Value {
    pub fn get(&self, name: &str) -> Option<&Self> {
        let Self::Object(fields) = self else { return None };
        fields.iter().find_map(|(field, value)| (field == name).then_some(value))
    }

    pub fn text(&self) -> Option<&str> {
        if let Self::Text(text) = self { Some(text) } else { None }
    }

    /// A whole number that is not negative.
    pub fn count(&self) -> Option<u64> {
        match self {
            Self::Number(number) if *number >= 0.0 && number.fract() == 0.0 => Some(*number as u64),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Self] {
        if let Self::List(items) = self { items } else { &[] }
    }
}

/// `None` unless `text` is one complete value.
pub fn parse(text: &str) -> Option<Value> {
    let mut reader = Reader { rest: text };
    let value = reader.value(0)?;
    reader.skip_space();
    reader.rest.is_empty().then_some(value)
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
    }

    /// Goes past `token` if it comes next.
    fn take(&mut self, token: &str) -> Option<()> {
        self.skip_space();
        self.rest = self.rest.strip_prefix(token)?;
        Some(())
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        const DEEPEST: usize = 64;
        if depth > DEEPEST {
            return None;
        }
        self.skip_space();
        match self.rest.chars().next()? {
            '"' => self.string().map(Value::Text),
            '[' => {
                let mut items = Vec::new();
                self.items("[", "]", |reader| {
                    items.push(reader.value(depth + 1)?);
                    Some(())
                })?;
                Some(Value::List(items))
            }
            '{' => {
                let mut fields = Vec::new();
                self.items("{", "}", |reader| {
                    reader.skip_space();
                    let name = reader.string()?;
                    reader.take(":")?;
                    fields.push((name, reader.value(depth + 1)?));
                    Some(())
                })?;
                Some(Value::Object(fields))
            }
            _ => self.word(),
        }
    }

    fn items(
        &mut self,
        open: &str,
        close: &str,
        mut item: impl FnMut(&mut Self) -> Option<()>,
    ) -> Option<()> {
        self.take(open)?;
        if self.take(close).is_some() {
            return Some(());
        }
        loop {
            item(self)?;
            if self.take(",").is_none() {
                return self.take(close);
            }
        }
    }

    /// A number, or one of the three words of JSON.
    fn word(&mut self) -> Option<Value> {
        let end = self.rest.find([',', ']', '}', ' ', '\t', '\r', '\n']).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(match word {
            "null" => Value::Null,
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            // Rust would also read "inf" and "nan".
            _ if word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) => {
                Value::Number(word.parse().ok().filter(|number: &f64| number.is_finite())?)
            }
            _ => return None,
        })
    }

    fn string(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut chars = self.rest.strip_prefix('"')?.chars();
        loop {
            out.push(match chars.next()? {
                '"' => break,
                '\\' => match chars.next()? {
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => {
                        let first = unit(&mut chars)?;
                        // Characters beyond the first 65536 are written as two halves.
                        let second = if (0xd800..0xdc00).contains(&first) {
                            (chars.next()? == '\\' && chars.next()? == 'u').then_some(())?;
                            Some(unit(&mut chars)?)
                        } else {
                            None
                        };
                        char::decode_utf16([first].into_iter().chain(second)).next()?.ok()?
                    }
                    c @ ('"' | '\\' | '/') => c,
                    _ => return None,
                },
                c if (c as u32) < 0x20 => return None,
                c => c,
            });
        }
        self.rest = chars.as_str();
        Some(out)
    }
}

fn unit(chars: &mut std::str::Chars<'_>) -> Option<u16> {
    let digits = chars.as_str().get(..4)?;
    *chars = chars.as_str()[4..].chars();
    digits.bytes().all(|b| b.is_ascii_hexdigit()).then(|| u16::from_str_radix(digits, 16).ok())?
}

/// Text as JSON writes it.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_kind_of_value() {
        let value =
            parse(r#" {"a": [1, -2.5e1, true, null], "b\n": {"c": "\u00e7\ud83d\ude00/"}, "d": []} "#);
        let value = value.unwrap();
        let items = value.get("a").unwrap().list();
        assert_eq!(items, [Value::Number(1.0), Value::Number(-25.0), Value::Bool(true), Value::Null]);
        assert_eq!((items[0].count(), items[1].count()), (Some(1), None));
        assert_eq!(value.get("b\n").and_then(|b| b.get("c")).and_then(Value::text), Some("ç😀/"));
        assert_eq!(value.get("d"), Some(&Value::List(Vec::new())));
        assert_eq!(value.get("e"), None);
    }

    #[test]
    fn rejects_what_is_not_json() {
        for bad in
            ["", "{", "[1,]", "[1 2]", "{\"a\"}", "\"a", "\"\\x\"", "\"\\ud800\"", "nan", "1 1", "\"\\u12é\""]
        {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&"[".repeat(100_000)), None);
    }

    #[test]
    fn reads_what_it_writes() {
        let text = "a \"b\" \\ \n\u{1} ş";
        assert_eq!(parse(&quoted(text)), Some(Value::Text(text.into())));
    }
}

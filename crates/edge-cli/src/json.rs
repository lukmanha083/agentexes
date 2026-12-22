//! A reader of JSON (RFC 8259), for manifests as people write them.

/// A JSON value. An object keeps its members in the order written.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// A number written without fraction or exponent, within 64 bits.
    Int(i64),
    Float(f64),
    Text(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// Deepest nesting read: the Edge Data Model's (C3 §2.2).
const MAX_DEPTH: usize = 16;

/// Reads the one JSON value that `text` is. An error says where.
pub fn parse(text: &str) -> Result<Json, String> {
    let mut reader = Reader {
        bytes: text.as_bytes(),
        at: 0,
    };
    let value = reader.value(0)?;
    reader.space();
    match reader.at == reader.bytes.len() {
        true => Ok(value),
        false => Err(reader.error("something follows the value")),
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn error(&self, what: &str) -> String {
        let before = &self.bytes[..self.at.min(self.bytes.len())];
        let line = before.iter().filter(|b| **b == b'\n').count() + 1;
        let column = before.iter().rev().take_while(|b| **b != b'\n').count() + 1;
        format!("line {line}, column {column}: {what}")
    }

    fn space(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.bytes.get(self.at) == Some(&byte);
        self.at += usize::from(found);
        found
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if !self.bytes[self.at..].starts_with(word.as_bytes()) {
            return Err(self.error("not a value"));
        }
        self.at += word.len();
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        self.space();
        match self.bytes.get(self.at) {
            Some(b'n') => self.word("null", Json::Null),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'"') => self.text().map(Json::Text),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'[' | b'{') if depth >= MAX_DEPTH => Err(self.error("nested too deep")),
            Some(b'[') => {
                self.at += 1;
                let mut array = Vec::new();
                self.space();
                if self.eat(b']') {
                    return Ok(Json::Array(array));
                }
                loop {
                    array.push(self.value(depth + 1)?);
                    self.space();
                    if self.eat(b']') {
                        return Ok(Json::Array(array));
                    }
                    if !self.eat(b',') {
                        return Err(self.error("`,` or `]` expected"));
                    }
                }
            }
            Some(b'{') => {
                self.at += 1;
                let mut object: Vec<(String, Json)> = Vec::new();
                self.space();
                if self.eat(b'}') {
                    return Ok(Json::Object(object));
                }
                loop {
                    self.space();
                    if self.bytes.get(self.at) != Some(&b'"') {
                        return Err(self.error("a key in quotes expected"));
                    }
                    let key = self.text()?;
                    if object.iter().any(|(other, _)| *other == key) {
                        return Err(self.error(&format!("the key `{key}` is there twice")));
                    }
                    self.space();
                    if !self.eat(b':') {
                        return Err(self.error("`:` expected"));
                    }
                    object.push((key, self.value(depth + 1)?));
                    self.space();
                    if self.eat(b'}') {
                        return Ok(Json::Object(object));
                    }
                    if !self.eat(b',') {
                        return Err(self.error("`,` or `}` expected"));
                    }
                }
            }
            Some(_) => Err(self.error("not a value")),
            None => Err(self.error("the text ends where a value is expected")),
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let from = self.at;
        let digits = |reader: &mut Self| {
            let from = reader.at;
            while matches!(reader.bytes.get(reader.at), Some(b'0'..=b'9')) {
                reader.at += 1;
            }
            reader.at - from
        };
        self.eat(b'-');
        let whole = self.at;
        if digits(self) == 0 || (self.bytes[whole] == b'0' && self.at - whole > 1) {
            return Err(self.error("not a number"));
        }
        let mut float = false;
        if self.eat(b'.') {
            float = true;
            if digits(self) == 0 {
                return Err(self.error("not a number"));
            }
        }
        if self.eat(b'e') || self.eat(b'E') {
            float = true;
            let _ = self.eat(b'+') || self.eat(b'-');
            if digits(self) == 0 {
                return Err(self.error("not a number"));
            }
        }
        // Only ASCII was taken, so this is a str.
        let text = String::from_utf8_lossy(&self.bytes[from..self.at]);
        let number = match float {
            false => text.parse().ok().map(Json::Int),
            true => text
                .parse()
                .ok()
                .filter(|f: &f64| f.is_finite())
                .map(Json::Float),
        };
        number.ok_or_else(|| self.error("a number out of range"))
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self.bytes.get(self.at..self.at + 4);
        let unit = digits
            .and_then(|digits| core::str::from_utf8(digits).ok())
            .filter(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
            .ok_or_else(|| self.error("four hexadecimal digits expected"))?;
        self.at += 4;
        Ok(unit)
    }

    fn text(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut text = Vec::new();
        loop {
            let Some(&byte) = self.bytes.get(self.at) else {
                return Err(self.error("the text ends inside quotes"));
            };
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let Some(&escape) = self.bytes.get(self.at) else {
                        return Err(self.error("the text ends inside quotes"));
                    };
                    self.at += 1;
                    let char = match escape {
                        b'"' | b'\\' | b'/' => escape as char,
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut unit = self.hex4()?;
                            // A pair of surrogates is one character.
                            if (0xd800..0xdc00).contains(&unit)
                                && self.bytes[self.at..].starts_with(b"\\u")
                            {
                                self.at += 2;
                                let low = self.hex4()?;
                                if !(0xdc00..0xe000).contains(&low) {
                                    return Err(self.error("half a character"));
                                }
                                unit = 0x1_0000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                            }
                            char::from_u32(unit).ok_or_else(|| self.error("half a character"))?
                        }
                        _ => return Err(self.error("an escape JSON does not have")),
                    };
                    text.extend(char.encode_utf8(&mut [0; 4]).as_bytes());
                }
                0..=0x1f => return Err(self.error("a control character inside quotes")),
                _ => text.push(byte),
            }
        }
        // The input was a str and was cut only at ASCII bytes.
        String::from_utf8(text).map_err(|_| self.error("not UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read() {
        let json = parse(
            r#" { "name": "env-sensor", "seq": 14, "neg": -3, "half": 0.5, "big": 1e3,
                 "on": true, "off": false, "none": null,
                 "list": [1, [2, 3], {}], "empty": [], "text": "a\"b\\c\n\u00e9\ud83d\ude00" } "#,
        )
        .expect("JSON");
        let Json::Object(members) = json else {
            panic!("an object");
        };
        let get = |key: &str| &members.iter().find(|(k, _)| k == key).expect(key).1;
        assert_eq!(get("name"), &Json::Text("env-sensor".into()));
        assert_eq!(get("seq"), &Json::Int(14));
        assert_eq!(get("neg"), &Json::Int(-3));
        assert_eq!(get("half"), &Json::Float(0.5));
        assert_eq!(get("big"), &Json::Float(1000.0));
        assert_eq!(get("on"), &Json::Bool(true));
        assert_eq!(get("none"), &Json::Null);
        assert_eq!(get("empty"), &Json::Array(vec![]));
        assert_eq!(get("text"), &Json::Text("a\"b\\c\né😀".into()));
        assert_eq!(
            get("list"),
            &Json::Array(vec![
                Json::Int(1),
                Json::Array(vec![Json::Int(2), Json::Int(3)]),
                Json::Object(vec![])
            ])
        );
        assert_eq!(members[0].0, "name", "in the order written");
    }

    #[test]
    fn what_is_not_json_is_refused_with_its_place() {
        for bad in [
            "",
            "{",
            "[1,]",
            "{\"a\":1,}",
            "{a: 1}",
            "{\"a\" 1}",
            "[1 2]",
            "01",
            "1.",
            "-",
            "1e",
            "tru",
            "\"open",
            "\"\\x\"",
            "\"\\u12\"",
            "\"\\ud83d\"",
            "\"a\nb\"",
            "1 2",
            "{\"a\":1,\"a\":2}",
            "99999999999999999999",
            "1e999",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse("{\n  \"a\": 1,\n  b\n}"),
            Err("line 3, column 3: a key in quotes expected".into())
        );
        let deep = "[".repeat(17) + &"]".repeat(17);
        assert!(parse(&deep).is_err());
        assert!(parse(&deep[1..deep.len() - 1]).is_ok());
    }
}

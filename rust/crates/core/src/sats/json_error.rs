//! What V8's `JSON.parse` says about a text that is not JSON. The TypeScript server keeps that message as the error of a
//! failed SatNOGS fetch and shows it, so this server writes the same words.

/// UTF-16 units, as JavaScript counts positions.
struct P {
    s: Vec<u16>,
    i: usize,
}

/// How far V8 goes into nested brackets before this stops looking (the message is then the generic one).
const DEPTH: usize = 512;
const EOF: &str = "Unexpected end of JSON input";

impl P {
    fn peek(&self) -> Option<u16> {
        self.s.get(self.i).copied()
    }

    fn is(&self, c: u8) -> bool {
        self.peek() == Some(u16::from(c))
    }

    fn digit(&self) -> bool {
        self.peek().is_some_and(|c| (48..=57).contains(&c))
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(9 | 10 | 13 | 32)) {
            self.i += 1;
        }
    }

    fn at(&self, what: &str) -> String {
        let before = &self.s[..self.i.min(self.s.len())];
        let line = 1 + before.iter().filter(|c| **c == 10).count();
        let col = 1 + before.iter().rev().take_while(|c| **c != 10).count();
        format!(
            "{what} in JSON at position {} (line {line} column {col})",
            self.i
        )
    }

    /// "Unexpected token 'x', "..." is not valid JSON", with V8's way of quoting a long source.
    fn token(&self) -> String {
        let Some(c) = self.peek() else {
            return EOF.into();
        };
        if c == u16::from(b'"') {
            return self.at("Unexpected string");
        }
        if self.digit() || c == u16::from(b'-') {
            return self.at("Unexpected number");
        }
        let n = self.s.len();
        let cut = |a: usize, b: usize| String::from_utf16_lossy(&self.s[a..b]);
        let tok = cut(self.i, self.i + 1);
        let src = if n < 21 {
            format!("\"{}\"", cut(0, n))
        } else if self.i < 10 {
            format!("\"{}\"...", cut(0, self.i + 10))
        } else if self.i >= n - 10 {
            format!("...\"{}\"", cut(self.i - 10, n))
        } else {
            format!("...\"{}\"...", cut(self.i - 10, self.i + 10))
        };
        format!("Unexpected token '{tok}', {src} is not valid JSON")
    }

    fn string(&mut self) -> Result<(), String> {
        self.i += 1;
        loop {
            let Some(c) = self.peek() else {
                return Err(self.at("Unterminated string"));
            };
            if c == u16::from(b'"') {
                self.i += 1;
                return Ok(());
            }
            if c < 32 {
                return Err(self.at("Bad control character in string literal"));
            }
            if c == u16::from(b'\\') {
                self.i += 1;
                let e = self.peek().and_then(|e| u8::try_from(e).ok());
                match e {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {}
                    Some(b'u') => {
                        for _ in 0..4 {
                            self.i += 1;
                            let hex = self
                                .peek()
                                .and_then(|h| u8::try_from(h).ok())
                                .is_some_and(|h| h.is_ascii_hexdigit());
                            if !hex {
                                return Err(self.at("Bad Unicode escape"));
                            }
                        }
                    }
                    None if self.peek().is_none() => return Err(EOF.into()),
                    _ => return Err(self.at("Bad escaped character")),
                }
            }
            self.i += 1;
        }
    }

    fn digits(&mut self) {
        while self.digit() {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Result<(), String> {
        if self.is(b'-') {
            self.i += 1;
            if !self.digit() {
                return Err(self.at("No number after minus sign"));
            }
        }
        if self.is(b'0') {
            self.i += 1;
            if self.digit() {
                return Err(self.at("Unexpected number"));
            }
        } else {
            self.digits();
        }
        if self.is(b'.') {
            self.i += 1;
            if !self.digit() {
                return Err(self.at("Unterminated fractional number"));
            }
            self.digits();
        }
        if self.is(b'e') || self.is(b'E') {
            self.i += 1;
            if self.is(b'+') || self.is(b'-') {
                self.i += 1;
            }
            if !self.digit() {
                return Err(self.at("Exponent part is missing a number"));
            }
            self.digits();
        }
        Ok(())
    }

    fn word(&mut self, w: &[u8]) -> Result<(), String> {
        for b in w {
            if !self.is(*b) {
                return Err(self.token());
            }
            self.i += 1;
        }
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Result<(), String> {
        if depth > DEPTH {
            return Err(EOF.into());
        }
        self.space();
        let Some(c) = self.peek() else {
            return Err(EOF.into());
        };
        match u8::try_from(c).unwrap_or(0) {
            b'"' => self.string(),
            b'-' | b'0'..=b'9' => self.number(),
            b't' => self.word(b"true"),
            b'f' => self.word(b"false"),
            b'n' => self.word(b"null"),
            b'[' => {
                self.i += 1;
                self.space();
                if self.is(b']') {
                    self.i += 1;
                    return Ok(());
                }
                loop {
                    self.value(depth + 1)?;
                    self.space();
                    if self.is(b',') {
                        self.i += 1;
                    } else if self.is(b']') {
                        self.i += 1;
                        return Ok(());
                    } else if self.peek().is_none() {
                        return Err(EOF.into());
                    } else {
                        return Err(self.at("Expected ',' or ']' after array element"));
                    }
                }
            }
            b'{' => {
                self.i += 1;
                self.space();
                if self.is(b'}') {
                    self.i += 1;
                    return Ok(());
                }
                let mut first = true;
                loop {
                    self.space();
                    if !self.is(b'"') {
                        return Err(self.at(if first {
                            "Expected property name or '}'"
                        } else {
                            "Expected double-quoted property name"
                        }));
                    }
                    first = false;
                    self.string()?;
                    self.space();
                    if !self.is(b':') {
                        return Err(self.at("Expected ':' after property name"));
                    }
                    self.i += 1;
                    self.value(depth + 1)?;
                    self.space();
                    if self.is(b',') {
                        self.i += 1;
                    } else if self.is(b'}') {
                        self.i += 1;
                        return Ok(());
                    } else {
                        return Err(self.at("Expected ',' or '}' after property value"));
                    }
                }
            }
            _ => Err(self.token()),
        }
    }
}

/// The message of the `SyntaxError` for `text`; None when it is JSON.
pub fn json_parse_error(text: &str) -> Option<String> {
    let mut p = P {
        s: text.encode_utf16().collect(),
        i: 0,
    };
    if let Err(e) = p.value(0) {
        return Some(e);
    }
    p.space();
    p.peek()
        .map(|_| p.at("Unexpected non-whitespace character after JSON"))
}

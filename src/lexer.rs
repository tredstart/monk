use crate::span::{Error, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    Char(char),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Eq,
    ColonEq,
    Colon,
    Comma,
    Dot,
    Annotation,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub starts_line: bool,
}

pub fn lex(src: &str) -> Result<Vec<Token>, Error> {
    Lexer::new(src).run()
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    column: usize,
    starts_line: bool,
    out: Vec<Token>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            column: 1,
            starts_line: true,
            out: Vec::new(),
        }
    }

    fn run(mut self) -> Result<Vec<Token>, Error> {
        loop {
            self.skip_trivia();
            let start = self.pos;
            let line = self.line;
            let column = self.column;
            let starts_line = self.starts_line;
            if self.at_end() {
                self.out.push(Token {
                    kind: TokenKind::Eof,
                    span: Span::new(start, start, line, column),
                    starts_line,
                });
                return Ok(self.out);
            }
            let kind = self.token()?;
            self.out.push(Token {
                kind,
                span: Span::new(start, self.pos, line, column),
                starts_line,
            });
            self.starts_line = false;
        }
    }

    fn token(&mut self) -> Result<TokenKind, Error> {
        let byte = self.bytes[self.pos];
        match byte {
            b'(' => {
                self.bump();
                Ok(TokenKind::LParen)
            }
            b')' => {
                self.bump();
                Ok(TokenKind::RParen)
            }
            b'[' => {
                self.bump();
                Ok(TokenKind::LBracket)
            }
            b']' => {
                self.bump();
                Ok(TokenKind::RBracket)
            }
            b',' => {
                self.bump();
                Ok(TokenKind::Comma)
            }
            b':' => {
                self.bump();
                if self.peek_byte() == Some(b'=') {
                    self.bump();
                    Ok(TokenKind::ColonEq)
                } else {
                    Ok(TokenKind::Colon)
                }
            }
            b'=' => {
                self.bump();
                Ok(TokenKind::Eq)
            }
            b'.' => {
                if self.next_is_digit() {
                    self.number()
                } else {
                    self.bump();
                    Ok(TokenKind::Dot)
                }
            }
            b'"' => self.string(),
            b'\'' => self.character(),
            b'-' if self.annotation_ahead() => {
                self.bump();
                self.bump();
                self.bump();
                Ok(TokenKind::Annotation)
            }
            b'-' if self.next_is_digit() => self.number(),
            b'0'..=b'9' => self.number(),
            b'<' | b'>' | b'!' if self.bytes.get(self.pos + 1) == Some(&b'=') => {
                let text = self.src[self.pos..self.pos + 2].to_string();
                self.bump();
                self.bump();
                Ok(TokenKind::Ident(text))
            }
            byte if is_delimiter(byte) => {
                let span = self.here();
                Err(Error::new(
                    format!("unexpected character `{}`", self.peek_char().unwrap_or('?')),
                    span,
                ))
            }
            _ => self.symbol(),
        }
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.peek_byte() {
                Some(b' ') | Some(b'\t') | Some(b'\r') => self.bump(),
                Some(b'\n') => {
                    self.bump();
                    self.starts_line = true;
                }
                Some(b'/') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                    while let Some(byte) = self.peek_byte() {
                        if byte == b'\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    fn symbol(&mut self) -> Result<TokenKind, Error> {
        let start = self.pos;
        while let Some(byte) = self.peek_byte() {
            if byte.is_ascii_whitespace() || is_delimiter(byte) {
                break;
            }
            self.bump();
        }
        let text = &self.src[start..self.pos];
        if text == "not" && self.peek_byte() == Some(b'=') {
            self.bump();
            return Ok(TokenKind::Ident("not=".to_string()));
        }
        if text.is_empty() {
            return Err(Error::new("empty symbol", self.here()));
        }
        Ok(TokenKind::Ident(text.to_string()))
    }

    fn number(&mut self) -> Result<TokenKind, Error> {
        let start = self.pos;
        if self.peek_byte() == Some(b'-') {
            self.bump();
        }
        if self.peek_byte() == Some(b'.') {
            self.bump();
            self.digits();
        } else {
            self.digits();
            if self.peek_byte() == Some(b'.') && self.next_is_digit() {
                self.bump();
                self.digits();
            }
        }
        let mut is_float = self.src[start..self.pos].contains('.');
        if matches!(self.peek_byte(), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek_byte(), Some(b'+') | Some(b'-')) {
                self.bump();
            }
            if !self.peek_is_digit() {
                let span = self.here();
                return Err(Error::new("number needs digits after the exponent", span));
            }
            self.digits();
        }
        let raw = &self.src[start..self.pos];
        if is_float {
            let text = if let Some(rest) = raw.strip_prefix("-.") {
                format!("-0.{rest}")
            } else if let Some(rest) = raw.strip_prefix('.') {
                format!("0.{rest}")
            } else {
                raw.to_string()
            };
            text.parse::<f64>()
                .map(TokenKind::Float)
                .map_err(|_| Error::new(format!("bad float literal `{raw}`"), self.here()))
        } else {
            raw.parse::<i64>().map(TokenKind::Int).map_err(|_| {
                Error::new(format!("integer literal `{raw}` is too large"), self.here())
            })
        }
    }

    fn string(&mut self) -> Result<TokenKind, Error> {
        let start = self.here();
        self.bump();
        let mut out = String::new();
        loop {
            let Some(ch) = self.peek_char() else {
                return Err(Error::new("unterminated string", start));
            };
            match ch {
                '"' => {
                    self.bump();
                    return Ok(TokenKind::Str(out));
                }
                '\\' => {
                    self.bump();
                    out.push(self.escape()?);
                }
                '\n' => return Err(Error::new("unterminated string", start)),
                _ => {
                    out.push(ch);
                    self.bump();
                }
            }
        }
    }

    fn character(&mut self) -> Result<TokenKind, Error> {
        let start = self.here();
        self.bump();
        let ch = match self.peek_char() {
            Some('\\') => {
                self.bump();
                self.escape()?
            }
            Some('\'') | Some('\n') | None => {
                return Err(Error::new("char literal needs one character", start));
            }
            Some(ch) => {
                self.bump();
                ch
            }
        };
        if self.peek_byte() != Some(b'\'') {
            return Err(Error::new("char literal needs one character", start));
        }
        self.bump();
        Ok(TokenKind::Char(ch))
    }

    fn escape(&mut self) -> Result<char, Error> {
        let span = self.here();
        let Some(ch) = self.peek_char() else {
            return Err(Error::new("unfinished escape", span));
        };
        let decoded = match ch {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' => '\0',
            '\\' => '\\',
            '"' => '"',
            '\'' => '\'',
            '/' => '/',
            _ => return Err(Error::new(format!("unknown escape `\\{ch}`"), span)),
        };
        self.bump();
        Ok(decoded)
    }

    fn digits(&mut self) {
        while self.peek_is_digit() {
            self.bump();
        }
    }

    fn annotation_ahead(&self) -> bool {
        self.bytes.get(self.pos..self.pos + 3) == Some(b"--@")
    }

    fn next_is_digit(&self) -> bool {
        matches!(self.bytes.get(self.pos + 1), Some(b'0'..=b'9'))
    }

    fn peek_is_digit(&self) -> bool {
        matches!(self.peek_byte(), Some(b'0'..=b'9'))
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn at_end(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn here(&self) -> Span {
        Span::new(self.pos, self.pos, self.line, self.column)
    }

    fn bump(&mut self) {
        let Some(ch) = self.peek_char() else {
            return;
        };
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
            self.starts_line = true;
        } else {
            self.column += 1;
        }
    }
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b':' | b'=' | b'.' | b'"' | b'\''
    )
}

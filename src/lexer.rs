//! Turns source text into tokens.

use crate::diag::{err, Pos, Res};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Keyword(&'static str),
    Int(u64),
    /// Kept as text so that `decimal` literals stay exact.
    Float(String),
    Str(String),
    Char(char),
    /// `$"text {value:spec} text"`
    Interp(Vec<Piece>),
    Sym(&'static str),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(String),
    /// The tokens of one `{...}`, and what follows its `:`.
    Code(Vec<Token>, String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub pos: Pos,
}

const KEYWORDS: &[&str] = &[
    "private", "extern", "var", "const", "func", "return", "if", "then", "else", "while", "for", "to", "foreach", "in",
    "do", "break", "continue", "match", "case", "and", "or", "not", "true", "false", "export",
    "class", "struct", "interface", "enum", "extends", "override", "static", "property", "new",
    "self", "this", "super", "defer", "null", "import", "namespace",
];

// Longest symbols first so that "->" wins over "-".
const SYMBOLS: &[&str] = &[
    "<<=", "<<", "&=", "|=", "&", "|", "->", "++", "--", "+=", "-=", "*=", "==", "<>", "<=", ">=", "..", "+", "-", "*", "/", "%", "^",
    "=", "<", ">", "(", ")", "{", "}", "[", "]", ",", ";", ":", ".", "?", "~",
];

struct Lexer {
    chars: Vec<char>,
    i: usize,
    pos: Pos,
}

impl Lexer {
    fn peek(&self, n: usize) -> Option<char> {
        self.chars.get(self.i + n).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.i += 1;
        if c == '\n' {
            self.pos.line += 1;
            self.pos.col = 1;
        } else {
            self.pos.col += 1;
        }
        Some(c)
    }

    fn skip_trivia(&mut self) -> Res<()> {
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some(c), _) if c.is_whitespace() => {
                    self.bump();
                }
                (Some('/'), Some('/')) => {
                    while !matches!(self.peek(0), None | Some('\n')) {
                        self.bump();
                    }
                }
                (Some('/'), Some('*')) => {
                    let start = self.pos;
                    self.bump();
                    self.bump();
                    loop {
                        match (self.peek(0), self.peek(1)) {
                            (Some('*'), Some('/')) => break,
                            (None, _) => return err(start, "unterminated block comment"),
                            _ => {
                                self.bump();
                            }
                        }
                    }
                    self.bump();
                    self.bump();
                }
                _ => return Ok(()),
            }
        }
    }

    fn digits(&mut self, out: &mut String) {
        while let Some(c) = self.peek(0) {
            if !c.is_ascii_digit() {
                break;
            }
            out.push(c);
            self.bump();
        }
    }

    fn number(&mut self) -> Res<Tok> {
        let start = self.pos;
        // `0x1F` and `0b1010`, with `_` allowed between digits.
        let radix = match (self.peek(0), self.peek(1)) {
            (Some('0'), Some('x' | 'X')) => 16,
            (Some('0'), Some('b' | 'B')) => 2,
            _ => 10,
        };
        if radix != 10 {
            self.bump();
            self.bump();
            let mut s = String::new();
            while let Some(c) = self.peek(0).filter(|c| c.is_ascii_alphanumeric() || *c == '_') {
                if c != '_' {
                    s.push(c);
                }
                self.bump();
            }
            return u64::from_str_radix(&s, radix)
                .map(Tok::Int)
                .or_else(|_| err(start, "invalid or too large hex or binary number"));
        }
        let mut s = String::new();
        self.digits(&mut s);
        let mut float = false;
        // "1..4" is a range, not the float "1."
        if self.peek(0) == Some('.') && self.peek(1).map_or(false, |c| c.is_ascii_digit()) {
            float = true;
            s.push('.');
            self.bump();
            self.digits(&mut s);
        }
        if matches!(self.peek(0), Some('e' | 'E')) {
            float = true;
            s.push('e');
            self.bump();
            if let Some(c @ ('+' | '-')) = self.peek(0) {
                s.push(c);
                self.bump();
            }
            self.digits(&mut s);
        }
        if self.peek(0).map_or(false, |c| c.is_alphanumeric() || c == '_') {
            return err(start, "invalid number literal");
        }
        if float {
            match s.parse::<f64>() {
                Ok(v) if v.is_finite() => Ok(Tok::Float(s)),
                _ => err(start, "invalid or out-of-range float literal"),
            }
        } else {
            s.parse()
                .map(Tok::Int)
                .or_else(|_| err(start, "integer literal is too large"))
        }
    }

    fn escaped(&mut self, start: Pos) -> Res<char> {
        match self.bump() {
            Some('\\') => match self.bump() {
                Some('n') => Ok('\n'),
                Some('t') => Ok('\t'),
                Some('r') => Ok('\r'),
                Some('\\') => Ok('\\'),
                Some('"') => Ok('"'),
                Some('\'') => Ok('\''),
                _ => err(start, "unknown escape sequence"),
            },
            Some('\n') | None => err(start, "unterminated literal"),
            Some('\0') => err(start, "NUL is not allowed in literals"),
            Some(c) => Ok(c),
        }
    }

    fn interpolated(&mut self, start: Pos) -> Res<Tok> {
        self.bump();
        self.bump();
        let mut pieces = Vec::new();
        let mut text = String::new();
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some('"'), _) => break,
                (Some('{'), Some('{')) | (Some('}'), Some('}')) => {
                    text.push(self.bump().expect("peeked"));
                    self.bump();
                }
                (Some('}'), _) => return err(self.pos, "write '}}' for a brace in a $ string"),
                (Some('{'), _) => {
                    self.bump();
                    if !text.is_empty() {
                        pieces.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(self.hole(start)?);
                }
                _ => text.push(self.escaped(start)?),
            }
        }
        self.bump();
        if !text.is_empty() {
            pieces.push(Piece::Text(text));
        }
        Ok(Tok::Interp(pieces))
    }

    /// Reads up to the `}` that closes a `{`, splitting off a `:spec`.
    fn hole(&mut self, start: Pos) -> Res<Piece> {
        let at = self.pos;
        let begin = self.i;
        let (mut depth, mut colon, mut quote) = (0i32, None, None);
        loop {
            let Some(c) = self.peek(0) else { return err(start, "unterminated '{' in a $ string") };
            if c == '\n' {
                return err(start, "unterminated '{' in a $ string");
            }
            match quote {
                Some(q) => {
                    if c == '\\' {
                        self.bump();
                    } else if c == q {
                        quote = None;
                    }
                }
                None => match c {
                    '"' | '\'' => quote = Some(c),
                    '(' | '[' | '{' => depth += 1,
                    '}' if depth == 0 => break,
                    ')' | ']' | '}' => depth -= 1,
                    ':' if depth == 0 => colon = Some(self.i),
                    _ => {}
                },
            }
            self.bump();
        }
        let end = self.i;
        self.bump();
        let code: String = self.chars[begin..colon.unwrap_or(end)].iter().collect();
        let spec: String = colon.map_or_else(String::new, |c| self.chars[c + 1..end].iter().collect());
        if code.trim().is_empty() || colon.is_some() && spec.is_empty() {
            return err(at, "empty '{}' or ':' in a $ string");
        }
        // Positions inside the hole point at the real source.
        let tokens = tokens_from(&code, at)?;
        Ok(Piece::Code(tokens, spec))
    }

    fn next(&mut self) -> Res<Token> {
        self.skip_trivia()?;
        let pos = self.pos;
        let tok = match self.peek(0) {
            None => Tok::Eof,
            Some(c) if c.is_ascii_digit() => self.number()?,
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let mut s = String::new();
                while let Some(c) = self.peek(0) {
                    if !(c.is_ascii_alphanumeric() || c == '_') {
                        break;
                    }
                    s.push(c);
                    self.bump();
                }
                match KEYWORDS.iter().find(|k| **k == s) {
                    Some(k) => Tok::Keyword(k),
                    None => Tok::Ident(s),
                }
            }
            Some('$') if self.peek(1) == Some('"') => self.interpolated(pos)?,
            Some('"') => {
                self.bump();
                let mut s = String::new();
                while self.peek(0) != Some('"') {
                    s.push(self.escaped(pos)?);
                }
                self.bump();
                Tok::Str(s)
            }
            Some('\'') => {
                self.bump();
                if self.peek(0) == Some('\'') {
                    return err(pos, "empty character literal");
                }
                let c = self.escaped(pos)?;
                if self.bump() != Some('\'') {
                    return err(pos, "a character literal holds exactly one character");
                }
                Tok::Char(c)
            }
            Some(c) => {
                let rest: String = self.chars[self.i..].iter().take(3).collect();
                match SYMBOLS.iter().find(|s| rest.starts_with(**s)) {
                    Some(s) => {
                        for _ in 0..s.len() {
                            self.bump();
                        }
                        Tok::Sym(s)
                    }
                    None => return err(pos, format!("unexpected character '{c}'")),
                }
            }
        };
        Ok(Token { tok, pos })
    }
}

fn tokens_from(src: &str, pos: Pos) -> Res<Vec<Token>> {
    let mut lx = Lexer { chars: src.chars().collect(), i: 0, pos };
    let mut out = Vec::new();
    loop {
        let t = lx.next()?;
        let done = t.tok == Tok::Eof;
        out.push(t);
        if done {
            return Ok(out);
        }
    }
}

pub fn lex(src: &str, file: u32) -> Res<Vec<Token>> {
    tokens_from(src.trim_start_matches('\u{feff}'), Pos { file, line: 1, col: 1 })
}

//! `oophaga fmt`: indentation and spacing. Line breaks and comments are kept.
//! The result must have exactly the same tokens as the input, or nothing is written.

use crate::lexer::{self, Piece, Tok, Token};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Literal,
    Symbol,
    LineComment,
    BlockComment,
}

struct Item {
    kind: Kind,
    text: String,
    /// Blank lines and line breaks before it.
    breaks: usize,
    /// Spaces before it on the same line, as written.
    spaces: usize,
}

const SYMBOLS: &[&str] = &[
    "<<=", "<<", "&=", "|=", "->", "++", "--", "+=", "-=", "*=", "==", "<>", "<=", ">=", "..",
];

/// Splits the source like the compiler does, but keeps comments and spacing.
fn scan(src: &str) -> Vec<Item> {
    let c: Vec<char> = src.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let mut out = Vec::new();
    let (mut i, mut breaks, mut spaces) = (0, 0, 0);
    // The end of a quoted literal that starts at `i`.
    let quoted = |mut i: usize, q: char| {
        i += 1;
        while i < c.len() && c[i] != q && c[i] != '\n' {
            i += if c[i] == '\\' { 2 } else { 1 };
        }
        (i + 1).min(c.len())
    };
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' {
            breaks += 1;
            spaces = 0;
            i += 1;
            continue;
        }
        if ch.is_whitespace() {
            spaces += 1;
            i += 1;
            continue;
        }
        let start = i;
        let kind = if ch == '/' && at(i + 1) == '/' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            Kind::LineComment
        } else if ch == '/' && at(i + 1) == '*' {
            i += 2;
            while i < c.len() && !(c[i] == '*' && at(i + 1) == '/') {
                i += 1;
            }
            i = (i + 2).min(c.len());
            Kind::BlockComment
        } else if ch == '"' || ch == '\'' {
            i = quoted(i, ch);
            Kind::Literal
        } else if ch == '$' && at(i + 1) == '"' {
            // Holes may contain strings of their own.
            i += 2;
            let mut depth = 0;
            while i < c.len() && c[i] != '\n' {
                match c[i] {
                    '\\' => i += 1,
                    '{' if depth == 0 && at(i + 1) == '{' => i += 1,
                    '{' => depth += 1,
                    '}' if depth > 0 => depth -= 1,
                    '"' | '\'' if depth > 0 => {
                        i = quoted(i, c[i]);
                        continue;
                    }
                    '"' => break,
                    _ => {}
                }
                i += 1;
            }
            i = (i + 1).min(c.len());
            Kind::Literal
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            while at(i).is_ascii_alphanumeric() || at(i) == '_' {
                i += 1;
            }
            Kind::Word
        } else if ch.is_ascii_digit() {
            while at(i).is_ascii_alphanumeric()
                || at(i) == '_'
                || at(i) == '.' && at(i + 1).is_ascii_digit()
                || matches!(at(i), '+' | '-') && matches!(at(i - 1), 'e' | 'E') && !src_is_hex(&c[start..i])
            {
                i += 1;
            }
            Kind::Literal
        } else {
            let rest: String = c[i..(i + 3).min(c.len())].iter().collect();
            i += SYMBOLS.iter().find(|s| rest.starts_with(**s)).map_or(1, |s| s.len());
            Kind::Symbol
        };
        let text: String = c[start..i].iter().collect();
        out.push(Item { kind, text: text.trim_end().to_string(), breaks, spaces });
        breaks = 0;
        spaces = 0;
    }
    out
}

fn src_is_hex(digits: &[char]) -> bool {
    digits.len() > 1 && matches!(digits[1], 'x' | 'X')
}

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "while", "for", "to", "foreach", "in", "do", "match", "case", "return",
    "and", "or", "not", "xor", "is", "as", "defer",
];

fn is_value_end(item: &Item) -> bool {
    match item.kind {
        Kind::Word => !KEYWORDS.contains(&item.text.as_str()),
        Kind::Literal => true,
        Kind::Symbol => matches!(item.text.as_str(), ")" | "]" | "}" | "?"),
        _ => false,
    }
}

/// Which `<` and `>` items hold type arguments, as opposed to comparing.
fn type_angles(items: &[Item]) -> Vec<bool> {
    let mut result = vec![false; items.len()];
    for i in 1..items.len() {
        if items[i].text != "<" || items[i - 1].kind != Kind::Word {
            continue;
        }
        let mut open = vec![i];
        let mut pairs = Vec::new();
        let mut j = i + 1;
        while j < items.len() && !open.is_empty() {
            let t = &items[j];
            match t.text.as_str() {
                "<" => open.push(j),
                ">" => pairs.extend([open.pop().expect("not empty"), j]),
                ">=" if open.len() == 1 => {
                    pairs.extend([open.pop().expect("not empty"), j]);
                }
                "," | "[" | "]" | "?" | "." | "(" | ")" | "->" => {}
                _ if t.kind == Kind::Word && !matches!(t.text.as_str(), "and" | "or" | "not" | "then") => {}
                _ if t.kind == Kind::Literal && t.text.starts_with(|c: char| c.is_ascii_digit()) => {}
                _ => break,
            }
            j += 1;
        }
        // A type list is followed by punctuation or the end of the line.
        let after = items.get(j);
        let ends = after.map_or(true, |t| {
            t.breaks > 0 || matches!(t.text.as_str(), "(" | ")" | "," | "=" | ";" | "{" | "}" | "[" | "]" | "?" | ">")
        });
        if open.is_empty() && ends {
            for p in pairs {
                result[p] = true;
            }
        }
    }
    result
}

/// How many spaces go between two items on one line.
fn gap(before: Option<&Item>, a: &Item, b: &Item, a_type: bool, b_type: bool) -> usize {
    let (x, y) = (a.text.as_str(), b.text.as_str());
    if matches!(b.kind, Kind::LineComment | Kind::BlockComment) {
        return b.spaces.max(1);
    }
    let symbol = |i: &Item, s: &str| i.kind == Kind::Symbol && i.text == s;
    // `>>` is a shift only when the two touch, so keep them as written.
    if a.text == ">" && (b.text == ">" || b.text == ">=") {
        return b.spaces.min(1);
    }
    // Type arguments hug their brackets; comparisons get spaces below.
    if b_type {
        return 0;
    }
    if a_type {
        if a.text == "<" {
            return 0;
        }
        return usize::from(!matches!(y, "(" | ")" | "," | ";" | "[" | "]" | "?" | "."));
    }
    if a.kind == Kind::Symbol {
        if matches!(x, "(" | "[" | "." | ".." | "~") {
            return 0;
        }
        // A sign, not a subtraction.
        if x == "-" && !before.map_or(false, is_value_end) {
            return 0;
        }
    }
    if b.kind == Kind::Symbol {
        if matches!(y, "," | ";" | ")" | "]" | ":" | "." | ".." | "?" | "++" | "--") {
            return 0;
        }
        if y == "(" {
            // Calls hug their parenthesis; keywords and operators do not.
            return usize::from(!(is_value_end(a) && x != "}" || x == "func"));
        }
        if y == "[" && is_value_end(a) && x != "}" {
            return 0;
        }
    }
    if symbol(a, "{") && symbol(b, "}") {
        return 0;
    }
    1
}

fn layout(items: &[Item]) -> String {
    let mut out = String::new();
    // For each open bracket, the output line it was opened on.
    let mut open: Vec<usize> = Vec::new();
    let mut line = 0;
    let mut continued = false;
    let angles = type_angles(items);
    for (i, item) in items.iter().enumerate() {
        let previous = i.checked_sub(1).map(|p| &items[p]);
        let new_line = previous.is_none() || item.breaks > 0;
        if new_line {
            if let Some(p) = previous {
                out.push('\n');
                let edge = p.text == "{" || item.text == "}";
                if item.breaks > 1 && !edge {
                    out.push('\n');
                }
                line += 1;
            }
            // Brackets closed at the start of the line do not indent it.
            let closing = items[i..]
                .iter()
                .enumerate()
                .take_while(|(n, t)| (*n == 0 || t.breaks == 0) && matches!(t.text.as_str(), ")" | "]" | "}"))
                .count();
            let mut lines: Vec<usize> = open[..open.len().saturating_sub(closing)].to_vec();
            lines.dedup();
            let code = previous.filter(|p| !matches!(p.kind, Kind::LineComment | Kind::BlockComment));
            let dangling = code.map_or(false, |p| {
                p.kind == Kind::Symbol && matches!(p.text.as_str(), "=" | "+" | "-" | "*" | "/" | "->" | "&" | "|")
                    || p.kind == Kind::Word && matches!(p.text.as_str(), "and" | "or")
            }) || matches!(item.text.as_str(), "and" | "or" | "+" | "." | "&" | "|");
            continued = dangling;
            let depth = lines.len() + usize::from(continued);
            out.push_str(&"    ".repeat(depth));
        } else if let Some(p) = previous {
            let before = i.checked_sub(2).map(|p| &items[p]);
            out.push_str(&" ".repeat(gap(before, p, item, angles[i - 1], angles[i])));
        }
        out.push_str(&item.text);
        if item.kind == Kind::Symbol {
            match item.text.as_str() {
                "(" | "[" | "{" => open.push(line),
                ")" | "]" | "}" => {
                    open.pop();
                }
                _ => {}
            }
        }
    }
    let _ = continued;
    out.push('\n');
    out
}

/// Tokens without their positions, for comparing two versions of a file.
fn shape(tokens: &[Token], out: &mut Vec<String>) {
    for (i, t) in tokens.iter().enumerate() {
        // Two touching `>` mean a shift, so that must survive formatting too.
        if let (Tok::Sym(">"), Some(n)) = (&t.tok, tokens.get(i + 1)) {
            if matches!(n.tok, Tok::Sym(">" | ">=")) && n.pos.line == t.pos.line && n.pos.col == t.pos.col + 1 {
                out.push("joined".into());
            }
        }
        match &t.tok {
            Tok::Interp(pieces) => {
                out.push("$".into());
                for p in pieces {
                    match p {
                        Piece::Text(s) => out.push(format!("text {s:?}")),
                        Piece::Code(inner, spec) => {
                            shape(inner, out);
                            out.push(format!("spec {spec:?}"));
                        }
                    }
                }
            }
            other => out.push(format!("{other:?}")),
        }
    }
}

pub fn format(src: &str) -> Result<String, String> {
    let tokens = |s: &str| {
        let t = lexer::lex(s, 0).map_err(|e| format!("{}:{}: {}", e.pos.line, e.pos.col, e.msg))?;
        let mut out = Vec::new();
        shape(&t, &mut out);
        Ok::<_, String>(out)
    };
    let before = tokens(src)?;
    let result = layout(&scan(src.trim_start_matches('\u{feff}')));
    if tokens(&result)? != before {
        return Err("formatting would change the meaning, so the file was left alone (please report this)".into());
    }
    Ok(result)
}

//! `oophaga complete <file> <line> <column>`: suggestions at the cursor, for editors.
//! The buffer is read from standard input. Every variable has a written type, so
//! this follows declarations rather than type checking half-written code.

use std::collections::HashMap;

use crate::ast::*;
use crate::lexer::{self, Tok, Token};

pub struct Item {
    pub label: String,
    pub kind: &'static str,
    pub detail: String,
}

fn item(label: impl Into<String>, kind: &'static str, detail: impl Into<String>) -> Item {
    Item { label: label.into(), kind, detail: detail.into() }
}

pub fn render(t: &TypeExpr) -> String {
    let mut s = match t.name.as_str() {
        "()" => format!("({})", t.args.first().map_or_else(String::new, render)),
        "func" => {
            let mut a: Vec<String> = t.args.iter().map(render).collect();
            let ret = a.pop().unwrap_or_default();
            format!("func({}) -> {ret}", a.join(", "))
        }
        name if t.args.is_empty() => name.to_string(),
        name => format!("{name}<{}>", t.args.iter().map(render).collect::<Vec<_>>().join(", ")),
    };
    for x in &t.suffix {
        match x {
            Suffix::Optional => s.push('?'),
            Suffix::Array(None) => s.push_str("[]"),
            Suffix::Array(Some(n)) => s.push_str(&format!("[{n}]")),
        }
    }
    s
}

fn signature(f: &Func) -> String {
    let params: Vec<String> = f.params.iter().map(|(n, t, _)| if n.is_empty() { render(t) } else { format!("{n}: {}", render(t)) }).collect();
    format!("({}) -> {}", params.join(", "), render(&f.ret))
}

/// The buffer with the cursor's line emptied of statements, so it parses.
pub fn without_line(src: &str, line: usize) -> String {
    src.lines()
        .enumerate()
        .map(|(i, text)| {
            if i + 1 != line {
                return text.to_string();
            }
            // Braces must stay or the rest of the file falls apart.
            let opens = text.matches('{').count();
            let closes = text.matches('}').count();
            "}".repeat(closes.saturating_sub(opens)) + &"{".repeat(opens.saturating_sub(closes))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct Cursor {
    /// Visible locals and parameters, with their types.
    locals: HashMap<String, String>,
    class: Option<String>,
}

/// Reads the type written after a `:`, returning it as text.
fn type_text(t: &[Token], mut i: usize) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    while i < t.len() {
        match &t[i].tok {
            Tok::Ident(s) => out.push_str(s),
            Tok::Keyword("func") => out.push_str("func"),
            Tok::Int(n) => out.push_str(&n.to_string()),
            Tok::Sym(s @ ("<" | "(" | "[")) => {
                depth += 1;
                out.push_str(s);
            }
            Tok::Sym(s @ (">" | "]")) => {
                depth -= 1;
                out.push_str(s);
            }
            Tok::Sym(")") if depth > 0 => {
                depth -= 1;
                out.push(')');
            }
            Tok::Sym("," ) if depth > 0 => out.push_str(", "),
            Tok::Sym("->") => out.push_str(" -> "),
            Tok::Sym(s @ ("?" | ".")) => out.push_str(s),
            _ => break,
        }
        i += 1;
    }
    out
}

/// Walks the tokens before the cursor, tracking which names are in scope.
fn scopes(tokens: &[Token], line: u32, col: u32) -> Cursor {
    let mut stack: Vec<(HashMap<String, String>, Option<String>)> = vec![(HashMap::new(), None)];
    let mut pending: HashMap<String, String> = HashMap::new();
    let mut class = None;
    let before = |p: crate::diag::Pos| p.line < line || p.line == line && p.col < col;
    for (i, t) in tokens.iter().enumerate() {
        if !before(t.pos) {
            break;
        }
        match &t.tok {
            Tok::Keyword("class" | "struct" | "interface") => {
                if let Some(Tok::Ident(n)) = tokens.get(i + 1).map(|t| &t.tok) {
                    class = Some(n.clone());
                }
            }
            Tok::Sym("{") => {
                stack.push((std::mem::take(&mut pending), class.take()));
            }
            Tok::Sym("}") if stack.len() > 1 => {
                stack.pop();
            }
            Tok::Ident(name) if matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Sym(":"))) => {
                let prev = i.checked_sub(1).map(|p| &tokens[p].tok);
                let ty = type_text(tokens, i + 2);
                match prev {
                    Some(Tok::Keyword("var" | "const")) => {
                        stack.last_mut().expect("never empty").0.insert(name.clone(), ty);
                    }
                    // Parameters and loop variables belong to the block that follows.
                    Some(Tok::Sym("(" | ",") | Tok::Keyword("for" | "foreach")) if !ty.is_empty() => {
                        pending.insert(name.clone(), ty);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let class = stack.iter().rev().find_map(|s| s.1.clone());
    let mut locals = HashMap::new();
    for (vars, _) in stack.into_iter().skip(1) {
        locals.extend(vars);
    }
    Cursor { locals, class }
}

/// The dotted chain ending at the cursor: `a.b().c[0].par` gives
/// `([a, b(), c[]], "par")`.
fn chain(prefix: &str) -> (Vec<String>, String) {
    let c: Vec<char> = prefix.chars().collect();
    let mut i = c.len();
    let word = |i: &mut usize| {
        let end = *i;
        while *i > 0 && (c[*i - 1].is_ascii_alphanumeric() || c[*i - 1] == '_') {
            *i -= 1;
        }
        c[*i..end].iter().collect::<String>()
    };
    let partial = word(&mut i);
    let mut parts = Vec::new();
    while i > 0 && c[i - 1] == '.' {
        i -= 1;
        let mut marks = String::new();
        while i > 0 && matches!(c[i - 1], ')' | ']') {
            let (close, open) = if c[i - 1] == ')' { (')', '(') } else { (']', '[') };
            let mut depth = 0;
            while i > 0 {
                i -= 1;
                if c[i] == close {
                    depth += 1;
                } else if c[i] == open {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            marks.insert_str(0, if open == '(' { "()" } else { "[]" });
        }
        let name = word(&mut i);
        if name.is_empty() {
            return (vec!["?".into()], partial);
        }
        parts.insert(0, name + &marks);
    }
    (parts, partial)
}

/// What one step of a chain refers to.
enum Value {
    /// An instance of a written type.
    Of(String),
    /// A type name itself, for enum values and static members.
    Type(String),
    Namespace(String),
}

/// `Dictionary<K, V>` to `(Dictionary, [K, V])`.
fn split_generic(t: &str) -> (&str, Vec<String>) {
    let Some(open) = t.find('<').filter(|_| t.ends_with('>')) else { return (t, Vec::new()) };
    let (mut args, mut depth, mut current) = (Vec::new(), 0, String::new());
    for ch in t[open + 1..t.len() - 1].chars() {
        match ch {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' if !current.ends_with('-') => depth -= 1,
            ',' if depth == 0 => {
                args.push(current.trim().to_string());
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    args.push(current.trim().to_string());
    (&t[..open], args)
}

const NUMBERS: &[&str] = &["int", "uint", "int8", "int16", "int32", "int64", "uint8", "uint16", "uint32", "uint64", "float", "double", "decimal"];

fn built_in(t: &str) -> Vec<Item> {
    let m = |name: &str, sig: &str| item(name, "method", sig);
    let mut out = Vec::new();
    if let Some(at) = t.rfind('[').filter(|_| t.ends_with(']')) {
        let el = &t[..at];
        out.push(item("length", "property", "int"));
        out.extend([
            m("add", &format!("({el}) -> void")),
            m("removeAt", "(int) -> void"),
            m("clear", "() -> void"),
            m("sort", "() -> void"),
            m("reverse", "() -> void"),
            m("contains", &format!("({el}) -> bool")),
            m("indexOf", &format!("({el}) -> int?")),
            m("map", "(func) -> array"),
            m("filter", &format!("(func({el}) -> bool) -> {t}")),
        ]);
        if el == "string" {
            out.push(m("join", "(string) -> string"));
        }
    } else if t.ends_with('?') || t.starts_with("Option<") {
        out.extend([m("hasValue", "() -> bool"), m("value", "()"), m("valueOr", "(default)")]);
    } else if t.starts_with("Result<") {
        out.extend([m("isOk", "() -> bool"), m("isErr", "() -> bool"), m("value", "()"), m("error", "()"), m("valueOr", "(default)")]);
    } else if t.starts_with("Dictionary<") {
        out.push(item("length", "property", "int"));
        out.extend([m("contains", "(key) -> bool"), m("remove", "(key) -> bool"), m("keys", "() -> array"), m("values", "() -> array")]);
    } else if t == "string" {
        out.push(item("length", "property", "int"));
        for (n, s) in [
            ("contains", "(string) -> bool"), ("startsWith", "(string) -> bool"), ("endsWith", "(string) -> bool"),
            ("indexOf", "(string) -> int?"), ("split", "(string) -> string[]"), ("replace", "(string, string) -> string"),
            ("trim", "() -> string"), ("toUpper", "() -> string"), ("toLower", "() -> string"),
            ("parseInt", "() -> int?"), ("parseInt64", "() -> int64?"), ("parseDecimal", "() -> decimal?"), ("parseDouble", "() -> double?"),
        ] {
            out.push(m(n, s));
        }
    } else if NUMBERS.contains(&t) {
        out.extend([
            m("toString", "() -> string"), m("toInt", "() -> int"), m("toInt64", "() -> int64"),
            m("toDouble", "() -> double"), m("toFloat", "() -> float"), m("toDecimal", "() -> decimal"),
            m("min", &format!("({t}) -> {t}")), m("max", &format!("({t}) -> {t}")), m("abs", &format!("() -> {t}")),
        ]);
        if matches!(t, "float" | "double" | "decimal") {
            out.extend([m("floor", "()"), m("ceil", "()"), m("round", "()"), m("trunc", "()")]);
        }
        if matches!(t, "float" | "double") {
            out.push(m("sqrt", "()"));
        }
    } else if matches!(t, "bool" | "char") {
        out.push(m("toString", "() -> string"));
    }
    out
}

pub struct World<'a> {
    pub program: &'a Program,
    /// Names each imported C header offers, by alias.
    pub c_names: HashMap<String, Vec<String>>,
}

impl World<'_> {
    fn decl(&self, name: &str) -> Option<&TypeDecl> {
        let base = split_generic(name).0;
        self.program.types.iter().find(|d| d.name == base || d.name.ends_with(&format!(".{base}")))
    }

    /// Fields and methods of a declared type, including inherited ones.
    fn members(&self, name: &str, statics: bool, inside: bool, depth: u32, out: &mut Vec<Item>) {
        if name == "Error" || name == "Exception" {
            out.push(item("message", "field", "string"));
            return;
        }
        let Some(d) = self.decl(name) else { return };
        if depth > 16 {
            return;
        }
        if d.kind == Kind::Enum {
            if statics {
                out.extend(d.values.iter().map(|v| item(&v.0, "value", &d.name)));
            }
            return;
        }
        // Type parameters stand for what was written at the use.
        let args = split_generic(name).1;
        let fill = |t: String| d.generics.iter().position(|g| *g == t).and_then(|i| args.get(i).cloned()).unwrap_or(t);
        for f in d.fields.iter().filter(|f| f.is_static == statics && (inside || !f.is_private)) {
            out.push(item(&f.name, "field", fill(render(&f.ty))));
        }
        for f in d.methods.iter().filter(|f| f.is_static == statics && (inside || !f.is_private)) {
            match f.name.split_once('.') {
                Some(("get", p)) => out.push(item(p, "property", fill(render(&f.ret)))),
                Some(_) => {}
                None => out.push(item(&f.name, "method", signature(f))),
            }
        }
        if !statics {
            for parent in &d.extends {
                self.members(&parent.name, false, false, depth + 1, out);
            }
            if d.kind == Kind::Class {
                out.push(item("dispose", "method", "() -> void"));
            }
        }
    }

    fn in_namespace(&self, ns: &str) -> Vec<Item> {
        if let Some(names) = self.c_names.get(ns) {
            return names.iter().map(|n| item(n, "value", "from C")).collect();
        }
        let strip = |n: &str| n.strip_prefix(ns).and_then(|r| r.strip_prefix('.')).map(str::to_string);
        let p = self.program;
        let mut out: Vec<Item> = Vec::new();
        out.extend(p.types.iter().filter_map(|d| Some(item(strip(&d.name)?, "class", "type"))));
        out.extend(p.funcs.iter().filter_map(|f| Some(item(strip(&f.name)?, "function", signature(f)))));
        out.extend(p.globals.iter().filter_map(|g| Some(item(strip(&g.name)?, "variable", render(&g.ty)))));
        out
    }

    fn start(&self, word: &str, cur: &Cursor) -> Option<Value> {
        let name = word.trim_end_matches(['(', ')', '[', ']']);
        let p = self.program;
        let ends = |full: &str| full == name || full.ends_with(&format!(".{name}"));
        if word.ends_with("()") {
            if let Some(f) = p.funcs.iter().find(|f| ends(&f.name)) {
                return Some(Value::Of(render(&f.ret)));
            }
        }
        if name == "self" {
            return cur.class.clone().map(Value::Of);
        }
        if let Some(t) = cur.locals.get(name) {
            return Some(Value::Of(t.clone()));
        }
        if let Some(class) = &cur.class {
            let mut members = Vec::new();
            self.members(class, false, true, 0, &mut members);
            if let Some(m) = members.iter().find(|m| m.label == name) {
                return Some(Value::Of(m.detail.rsplit(" -> ").next().unwrap_or(&m.detail).to_string()));
            }
        }
        if let Some(g) = p.globals.iter().find(|g| ends(&g.name)) {
            return Some(Value::Of(render(&g.ty)));
        }
        if self.decl(name).is_some() {
            return Some(Value::Type(name.to_string()));
        }
        let ns = self.c_names.contains_key(name) || p.namespaces.iter().any(|n| n == name);
        let renamed = p.renames.iter().find_map(|r| r.get(name));
        ns.then(|| Value::Namespace(name.to_string())).or_else(|| renamed.map(|n| Value::Namespace(n.clone())))
    }

    /// Applies the `()` and `[]` that follow a name.
    fn apply(mut t: String, marks: &str) -> String {
        for m in marks.as_bytes().chunks(2) {
            if m == b"[]" {
                t = if let Some(at) = t.rfind('[').filter(|_| t.ends_with(']')) {
                    t[..at].to_string()
                } else if t.starts_with("Dictionary<") {
                    split_generic(&t).1.pop().unwrap_or_default()
                } else {
                    "char".into()
                };
            }
        }
        t
    }

    fn step(&self, v: Value, part: &str) -> Option<Value> {
        let cut = part.find(['(', '[']).unwrap_or(part.len());
        let (name, marks) = part.split_at(cut);
        let called = marks.starts_with("()");
        let members = match &v {
            Value::Of(t) => {
                let mut list = built_in(t);
                self.members(t, false, false, 0, &mut list);
                list
            }
            Value::Type(t) => {
                let mut list = Vec::new();
                self.members(t, true, false, 0, &mut list);
                list
            }
            Value::Namespace(ns) => {
                if self.decl(name).is_some() {
                    return Some(Value::Type(name.to_string()));
                }
                self.in_namespace(ns)
            }
        };
        let found = members.into_iter().find(|m| m.label == name)?;
        if found.kind == "value" {
            return Some(Value::Of(found.detail));
        }
        let mut t = if found.kind == "method" || found.kind == "function" {
            found.detail.rsplit(" -> ").next()?.to_string()
        } else {
            found.detail
        };
        // `.value()` of an optional or result gives what is inside.
        if name == "value" && called {
            if let Value::Of(of) = &v {
                t = of.strip_suffix('?').map(str::to_string).unwrap_or_else(|| split_generic(of).1.first().cloned().unwrap_or_default());
            }
        }
        Some(Value::Of(Self::apply(t, if called { &marks[2..] } else { marks })))
    }

    pub fn complete(&self, src: &str, line: usize, column: usize) -> Vec<Item> {
        let text = src.lines().nth(line.saturating_sub(1)).unwrap_or("");
        let prefix: String = text.chars().take(column.saturating_sub(1)).collect();
        let (parts, partial) = chain(&prefix);
        // Lex what comes before the cursor; the rest may not even lex.
        let head: String = src.lines().take(line.saturating_sub(1)).map(|l| format!("{l}\n")).chain([prefix.clone()]).collect();
        let tokens = lexer::lex(&head, 0).or_else(|_| lexer::lex(&without_line(src, line), 0)).unwrap_or_default();
        let cur = scopes(&tokens, line as u32, column as u32);
        let mut out = Vec::new();

        if let Some((first, rest)) = parts.split_first() {
            let cut = first.find(['(', '[']).unwrap_or(first.len());
            let marks = &first[cut..];
            let mut value = self.start(first, &cur).map(|v| match v {
                Value::Of(t) => Value::Of(Self::apply(t, marks.strip_prefix("()").unwrap_or(marks))),
                other => other,
            });
            for part in rest {
                value = value.and_then(|v| self.step(v, part));
            }
            match value {
                Some(Value::Of(t)) => {
                    out = built_in(&t);
                    let inside = cur.class.as_deref() == Some(split_generic(&t).0);
                    self.members(&t, false, inside, 0, &mut out);
                }
                Some(Value::Type(t)) => self.members(&t, true, cur.class.as_deref() == Some(&t), 0, &mut out),
                Some(Value::Namespace(ns)) => out = self.in_namespace(&ns),
                None => {}
            }
        } else {
            let p = self.program;
            out.extend(cur.locals.iter().map(|(n, t)| item(n, "variable", t)));
            if let Some(class) = &cur.class {
                self.members(class, false, true, 0, &mut out);
            }
            out.extend(p.funcs.iter().filter(|f| !f.name.contains('.')).map(|f| item(&f.name, "function", signature(f))));
            out.extend(p.externs.iter().filter(|f| !f.name.contains('.')).map(|f| item(&f.name, "function", signature(f))));
            out.extend(p.globals.iter().filter(|g| !g.name.contains('.')).map(|g| item(&g.name, "variable", render(&g.ty))));
            out.extend(p.types.iter().filter(|d| !d.name.contains('.')).map(|d| item(&d.name, "class", "type")));
            let mut spaces: Vec<&String> = p.namespaces.iter().filter(|n| !n.is_empty()).chain(p.renames.iter().flat_map(|r| r.keys())).collect();
            spaces.sort();
            spaces.dedup();
            out.extend(spaces.into_iter().map(|n| item(n, "module", "namespace")));
            for n in ["print", "write", "readLine", "args", "readFile", "writeFile", "appendFile", "deleteFile", "fileExists", "assert", "ok", "err", "random", "clockMillis", "spawn", "waitFor", "channel", "send", "receive", "netListen", "netConnect", "netAccept", "netSend", "netReceive", "netClose"] {
                out.push(item(n, "function", "built in"));
            }
            for k in ["var", "const", "func", "if", "then", "else", "while", "for", "to", "foreach", "in", "do", "match", "case", "return", "break", "continue", "class", "struct", "interface", "enum", "extends", "export", "private", "static", "override", "import", "new", "self", "defer", "null", "true", "false", "and", "or", "not", "property", "namespace"] {
                out.push(item(k, "keyword", ""));
            }
            out.extend(["int", "string", "bool", "char", "float", "double", "decimal", "void", "Dictionary", "Result", "Error"].iter().map(|t| item(*t, "class", "type")));
        }
        out.retain(|i| i.label.starts_with(&partial));
        out.sort_by(|a, b| a.label.cmp(&b.label));
        out.dedup_by(|a, b| a.label == b.label);
        out
    }
}

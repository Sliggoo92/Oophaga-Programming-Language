//! `import "raylib.h" as rl;`
//!
//! Runs the C preprocessor over a header, reads the declarations it can
//! represent, and turns the ones a program actually mentions into ordinary
//! `extern` functions, structs and constants under the import's name.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::process::{Command, Stdio};

use crate::ast::*;
use crate::diag::{err, Pos, Res};

#[derive(Clone, Debug)]
enum CType {
    Void,
    Named(&'static str),
    /// Plain `char`, kept apart because `char*` means text.
    PlainChar,
    Struct(String),
    Ptr(Box<CType>, bool),
    Array(Box<CType>, u64),
    /// A function pointer; its return and parameter types when they can be read.
    Callback(Option<Box<(CType, Vec<CType>)>>),
    Bad(&'static str),
}

struct CFunc {
    ret: CType,
    params: Vec<CType>,
    variadic: bool,
    inline: bool,
}

#[derive(Default)]
struct Header {
    typedefs: HashMap<String, CType>,
    /// Struct key to its fields; `None` if only declared or a union.
    structs: HashMap<String, Option<Vec<(String, CType)>>>,
    /// Struct key to the name a program uses for it.
    public: HashMap<String, String>,
    funcs: HashMap<String, CFunc>,
    enums: HashMap<String, i128>,
    macros: HashSet<String>,
    function_macros: HashSet<String>,
    long_bytes: u32,
    anonymous: u32,
}

/// Runs the C compiler with `args`, feeding it `input`.
fn run_cc(args: &[&str], input: &str) -> Result<String, String> {
    let cc = crate::c_compiler();
    let mut cmd = Command::new(&cc[0]);
    cmd.args(&cc[1..]).args(args);
    if let Ok(flags) = std::env::var("OOFLAGS") {
        cmd.args(flags.split_whitespace());
    }
    let mut child = cmd
        .args(["-x", "c", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start the C compiler: {e}"))?;
    child.stdin.take().expect("piped").write_all(input.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(text.lines().find(|l| l.contains("error")).unwrap_or("the C compiler failed").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---------------------------------------------------------------- tokens ----

fn tokenize(src: &str) -> Vec<String> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_alphanumeric() || c == b'_' {
            // Numbers may hold a point or a signed exponent.
            let number = c.is_ascii_digit();
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || b[i] == b'_'
                    || number && (b[i] == b'.' || matches!(b[i], b'+' | b'-') && matches!(b[i - 1], b'e' | b'E' | b'p' | b'P')))
            {
                i += 1;
            }
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
        } else if src[i..].starts_with("...") {
            i += 3;
        } else if src[i..].starts_with("<<") || src[i..].starts_with(">>") {
            i += 2;
        } else {
            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }
        out.push(src[start..i].to_string());
    }
    out
}

/// Skips a bracketed group starting at `i`; returns the index after it.
fn skip_group(t: &[String], mut i: usize) -> usize {
    let mut depth = 0;
    while i < t.len() {
        match t[i].as_str() {
            "(" | "{" | "[" => depth += 1,
            ")" | "}" | "]" => {
                depth -= 1;
                if depth <= 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

/// Removes compiler extensions that carry no meaning here.
fn strip(t: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        match t[i].as_str() {
            "__attribute__" | "__attribute" | "__asm__" | "__asm" | "__declspec" | "_Alignas" => i = skip_group(&t, i + 1),
            "__extension__" | "__restrict" | "__restrict__" | "restrict" | "_Noreturn" => i += 1,
            "__const" | "__const__" => {
                out.push("const".into());
                i += 1;
            }
            "__inline" | "__inline__" => {
                out.push("inline".into());
                i += 1;
            }
            "__signed__" => {
                out.push("signed".into());
                i += 1;
            }
            "__volatile__" | "volatile" => i += 1,
            _ => {
                out.push(t[i].clone());
                i += 1;
            }
        }
    }
    out
}

// ------------------------------------------------------------- constants ----

#[derive(Clone, Copy)]
enum Num {
    Int(i128),
    Float(f64, bool),
}

/// A small evaluator for the constant expressions found in enums and macros.
struct Eval<'a> {
    t: &'a [String],
    i: usize,
    known: &'a HashMap<String, i128>,
}

impl Eval<'_> {
    fn peek(&self) -> &str {
        self.t.get(self.i).map_or("", String::as_str)
    }
    fn binary(&mut self, level: usize) -> Option<Num> {
        const LEVELS: [&[&str]; 6] = [&["|"], &["^"], &["&"], &["<<", ">>"], &["+", "-"], &["*", "/", "%"]];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut a = self.binary(level + 1)?;
        while LEVELS[level].contains(&self.peek()) {
            let op = self.peek().to_string();
            self.i += 1;
            let b = self.binary(level + 1)?;
            a = match (a, b) {
                (Num::Int(x), Num::Int(y)) => Num::Int(match op.as_str() {
                    "|" => x | y,
                    "^" => x ^ y,
                    "&" => x & y,
                    "<<" => x.checked_shl(y.try_into().ok()?)?,
                    ">>" => x.checked_shr(y.try_into().ok()?)?,
                    "+" => x.checked_add(y)?,
                    "-" => x.checked_sub(y)?,
                    "*" => x.checked_mul(y)?,
                    "/" => x.checked_div(y)?,
                    _ => x.checked_rem(y)?,
                }),
                (a, b) => {
                    let split = |n| match n {
                        Num::Int(v) => (v as f64, false),
                        Num::Float(v, single) => (v, single),
                    };
                    let ((x, s1), (y, s2)) = (split(a), split(b));
                    let v = match op.as_str() {
                        "+" => x + y,
                        "-" => x - y,
                        "*" => x * y,
                        "/" => x / y,
                        _ => return None,
                    };
                    Num::Float(v, s1 || s2)
                }
            };
        }
        Some(a)
    }
    fn unary(&mut self) -> Option<Num> {
        let t = self.peek().to_string();
        self.i += 1;
        match t.as_str() {
            "-" => match self.unary()? {
                Num::Int(v) => Some(Num::Int(v.checked_neg()?)),
                Num::Float(v, s) => Some(Num::Float(-v, s)),
            },
            "+" => self.unary(),
            "~" => match self.unary()? {
                Num::Int(v) => Some(Num::Int(!v)),
                _ => None,
            },
            "(" => {
                // A cast such as `(float)` or `(unsigned int)` is skipped.
                const CASTS: [&str; 8] = ["int", "unsigned", "float", "double", "long", "short", "char", "signed"];
                if CASTS.contains(&self.peek()) {
                    while CASTS.contains(&self.peek()) {
                        self.i += 1;
                    }
                    self.i += 1;
                    return self.unary();
                }
                let v = self.binary(0)?;
                (self.peek() == ")").then(|| self.i += 1)?;
                Some(v)
            }
            s if s.starts_with(|c: char| c.is_ascii_digit()) => number(s),
            s => self.known.get(s).map(|&v| Num::Int(v)),
        }
    }
}

fn number(s: &str) -> Option<Num> {
    let lower = s.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("0x") {
        return i128::from_str_radix(hex.trim_end_matches(['u', 'l']), 16).ok().map(Num::Int);
    }
    if lower.contains('.') || lower.contains('e') {
        let single = lower.ends_with('f');
        return lower.trim_end_matches(['f', 'l']).parse().ok().map(|v| Num::Float(v, single));
    }
    let digits = lower.trim_end_matches(['u', 'l']);
    let radix = if digits.len() > 1 && digits.starts_with('0') { 8 } else { 10 };
    i128::from_str_radix(digits, radix).ok().map(Num::Int)
}

fn evaluate(t: &[String], known: &HashMap<String, i128>) -> Option<Num> {
    let mut e = Eval { t, i: 0, known };
    let v = e.binary(0)?;
    (e.i == t.len()).then_some(v)
}

// ---------------------------------------------------------- declarations ----

impl Header {
    /// The type words at the start of a declaration.
    fn base(&mut self, t: &[String], i: &mut usize, is_const: &mut bool) -> CType {
        let (mut words, mut longs, mut unsigned, mut signed): (Vec<&str>, u32, bool, bool) = (Vec::new(), 0, false, false);
        let mut named = None;
        while *i < t.len() {
            match t[*i].as_str() {
                "typedef" | "extern" | "static" | "inline" | "register" => {}
                "const" => *is_const = true,
                "unsigned" => unsigned = true,
                "signed" => signed = true,
                "long" => longs += 1,
                w @ ("void" | "char" | "short" | "int" | "float" | "double" | "_Bool") => words.push(w),
                "struct" | "union" | "enum" => {
                    named = Some(self.tagged(t, i));
                    continue;
                }
                w => {
                    let free = named.is_none() && words.is_empty() && longs == 0 && !unsigned && !signed;
                    match self.typedefs.get(w) {
                        Some(ty) if free => named = Some(ty.clone()),
                        _ => break,
                    }
                }
            }
            *i += 1;
        }
        if let Some(n) = named {
            return n;
        }
        let int = |bits: u32| match (bits, unsigned) {
            (8, false) => CType::Named("int8"),
            (8, true) => CType::Named("uint8"),
            (16, false) => CType::Named("int16"),
            (16, true) => CType::Named("uint16"),
            (32, false) => CType::Named("int"),
            (32, true) => CType::Named("uint"),
            (_, false) => CType::Named("int64"),
            (_, true) => CType::Named("uint64"),
        };
        match words.first().copied() {
            Some("void") => CType::Void,
            Some("_Bool") => CType::Named("bool"),
            Some("float") => CType::Named("float"),
            Some("double") if longs == 0 => CType::Named("double"),
            Some("double") => CType::Bad("uses 'long double'"),
            Some("char") if signed || unsigned => int(8),
            Some("char") => CType::PlainChar,
            Some("short") => int(16),
            _ if longs >= 2 => int(64),
            _ if longs == 1 => int(self.long_bytes * 8),
            _ if unsigned || signed || !words.is_empty() => int(32),
            _ => CType::Bad("uses a type this reader does not know"),
        }
    }

    /// `struct Tag { ... }`, `union ...` or `enum ...`.
    fn tagged(&mut self, t: &[String], i: &mut usize) -> CType {
        let kind = t[*i].clone();
        *i += 1;
        let mut tag = None;
        if *i < t.len() && t[*i] != "{" {
            tag = Some(t[*i].clone());
            *i += 1;
        }
        let body = if *i < t.len() && t[*i] == "{" {
            let end = skip_group(t, *i);
            let inner = &t[*i + 1..end.saturating_sub(1)];
            *i = end;
            Some(inner)
        } else {
            None
        };
        if kind == "enum" {
            if let Some(body) = body {
                self.enumerators(body);
            }
            return CType::Named("int");
        }
        let key = match tag {
            Some(tag) => format!("{kind} {tag}"),
            None => {
                self.anonymous += 1;
                format!("anonymous {}", self.anonymous)
            }
        };
        let fields = match body {
            Some(body) if kind == "struct" => self.fields(body),
            _ => None,
        };
        let entry = self.structs.entry(key.clone()).or_default();
        if fields.is_some() {
            *entry = fields;
        }
        CType::Struct(key)
    }

    fn enumerators(&mut self, body: &[String]) {
        let mut next = 0;
        for item in body.split(|s| s == ",") {
            let Some(name) = item.first() else { continue };
            if item.get(1).map(String::as_str) == Some("=") {
                match evaluate(&item[2..], &self.enums) {
                    Some(Num::Int(v)) => next = v,
                    _ => continue,
                }
            }
            self.enums.insert(name.clone(), next);
            next += 1;
        }
    }

    /// Stars, a name, and array sizes.
    fn declarator(&mut self, t: &[String], i: &mut usize, mut ty: CType, mut is_const: bool) -> (Option<String>, CType) {
        while *i < t.len() && (t[*i] == "*" || t[*i] == "const") {
            if t[*i] == "*" {
                ty = CType::Ptr(Box::new(ty), is_const);
                is_const = false;
            }
            *i += 1;
        }
        // `(*name)(...)` is a function pointer.
        if *i + 1 < t.len() && t[*i] == "(" && t[*i + 1] == "*" {
            let inside = skip_group(t, *i);
            let name = t[*i + 2..inside].iter().find(|s| s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')).cloned();
            *i = inside;
            let mut signature = None;
            if *i < t.len() && t[*i] == "(" {
                let end = skip_group(t, *i);
                let (params, variadic) = self.params(&t[*i + 1..end - 1]);
                if !variadic {
                    signature = Some(Box::new((ty.clone(), params)));
                }
                *i = end;
            } else if *i < t.len() && t[*i] == "[" {
                *i = skip_group(t, *i);
            }
            return (name, CType::Callback(signature));
        }
        let mut name = None;
        if *i < t.len() && t[*i].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            name = Some(t[*i].clone());
            *i += 1;
        }
        let mut sizes = Vec::new();
        while *i < t.len() && t[*i] == "[" {
            let end = skip_group(t, *i);
            sizes.push(match evaluate(&t[*i + 1..end - 1], &self.enums) {
                Some(Num::Int(n)) if n > 0 && n <= 1024 => n as u64,
                _ => 0,
            });
            *i = end;
        }
        for n in sizes.into_iter().rev() {
            ty = CType::Array(Box::new(ty), n);
        }
        (name, ty)
    }

    fn fields(&mut self, body: &[String]) -> Option<Vec<(String, CType)>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < body.len() {
            let mut is_const = false;
            let base = self.base(body, &mut i, &mut is_const);
            loop {
                let (name, ty) = self.declarator(body, &mut i, base.clone(), is_const);
                // Bit fields and unnamed members cannot be laid out.
                out.push((name?, ty));
                match body.get(i).map(String::as_str) {
                    Some(",") => i += 1,
                    Some(";") => {
                        i += 1;
                        break;
                    }
                    _ => return None,
                }
            }
        }
        Some(out)
    }

    fn name_struct(&mut self, ty: &CType, name: &str) {
        if let CType::Struct(key) = ty {
            self.public.entry(key.clone()).or_insert_with(|| name.to_string());
        }
    }

    /// One top-level declaration, without its closing `;` or body.
    fn declaration(&mut self, t: &[String], has_body: bool) {
        if t.is_empty() {
            return;
        }
        let typedef = t[0] == "typedef";
        let inline = has_body || t.iter().any(|s| s == "static" || s == "inline");
        let (mut i, mut is_const) = (0, false);
        let base = self.base(t, &mut i, &mut is_const);
        while i < t.len() {
            let (name, ty) = self.declarator(t, &mut i, base.clone(), is_const);
            let Some(name) = name else { return };
            if typedef {
                if t.get(i).map(String::as_str) == Some("(") {
                    i = skip_group(t, i);
                    self.typedefs.insert(name, CType::Callback(None));
                } else {
                    self.name_struct(&ty, &name);
                    self.typedefs.insert(name, ty);
                }
            } else if t.get(i).map(String::as_str) == Some("(") {
                let end = skip_group(t, i);
                let (params, variadic) = self.params(&t[i + 1..end - 1]);
                self.funcs.insert(name, CFunc { ret: ty, params, variadic, inline });
                return;
            }
            if t.get(i).map(String::as_str) == Some(",") {
                i += 1;
            } else {
                return;
            }
        }
    }

    fn params(&mut self, t: &[String]) -> (Vec<CType>, bool) {
        let mut out = Vec::new();
        let mut variadic = false;
        let mut start = 0;
        let mut i = 0;
        while i <= t.len() {
            if i < t.len() && t[i] == "(" {
                i = skip_group(t, i);
                continue;
            }
            if i == t.len() || t[i] == "," {
                let part = &t[start..i];
                start = i + 1;
                if part.first().map(String::as_str) == Some("...") {
                    variadic = true;
                } else if !part.is_empty() && !(part.len() == 1 && part[0] == "void") {
                    let (mut j, mut is_const) = (0, false);
                    let base = self.base(part, &mut j, &mut is_const);
                    let (_, ty) = self.declarator(part, &mut j, base, is_const);
                    // Arrays passed as parameters are pointers.
                    out.push(match ty {
                        CType::Array(e, _) => CType::Ptr(e, is_const),
                        other => other,
                    });
                }
            }
            i += 1;
        }
        (out, variadic)
    }

    fn read(include: &str) -> Result<Header, String> {
        let text = run_cc(&["-E", "-dD"], include)?;
        let mut h = Header { long_bytes: 8, ..Header::default() };
        let mut code = String::new();
        for line in text.lines() {
            if let Some(def) = line.strip_prefix("#define ") {
                let end = def.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(def.len());
                let (name, rest) = def.split_at(end);
                if name == "__SIZEOF_LONG__" {
                    h.long_bytes = rest.trim().parse().unwrap_or(8);
                } else if rest.starts_with('(') {
                    h.function_macros.insert(name.to_string());
                } else if !name.starts_with('_') && !rest.trim().is_empty() {
                    h.macros.insert(name.to_string());
                }
            } else if !line.starts_with('#') {
                code.push_str(line);
                code.push('\n');
            }
        }
        h.typedefs.insert("__builtin_va_list".into(), CType::Bad("takes a va_list"));
        let t = strip(tokenize(&code));
        let (mut i, mut start) = (0, 0);
        while i < t.len() {
            match t[i].as_str() {
                ";" => {
                    let part = t[start..i].to_vec();
                    h.declaration(&part, false);
                    i += 1;
                    start = i;
                }
                // A function body: keep the signature, skip the code.
                "{" if i > start && t[i - 1] == ")" => {
                    let part = t[start..i].to_vec();
                    h.declaration(&part, true);
                    i = skip_group(&t, i);
                    start = i;
                }
                "{" | "(" | "[" => i = skip_group(&t, i),
                _ => i += 1,
            }
        }
        Ok(h)
    }
}

// ------------------------------------------------------------- building ----

fn te(name: impl Into<String>, pos: Pos) -> TypeExpr {
    TypeExpr { name: name.into(), args: Vec::new(), suffix: Vec::new(), pos }
}

fn array_of(name: &str, pos: Pos) -> TypeExpr {
    let mut t = te(name, pos);
    t.suffix.push(Suffix::Array(None));
    t
}

fn expr(kind: ExprKind, pos: Pos) -> Expr {
    Expr { kind, pos }
}

fn func(name: String, params: Vec<(String, TypeExpr, Pos)>, ret: TypeExpr, body: Option<Vec<Stmt>>, pos: Pos) -> Func {
    Func { name, generics: Vec::new(), params, ret, body, export: true, is_static: false, is_override: false, is_private: false, pos }
}

/// What one imported header contributes to the program.
#[derive(Default)]
pub struct Imported {
    pub types: Vec<TypeDecl>,
    pub globals: Vec<VarDecl>,
    pub externs: Vec<Func>,
    /// Other C names for a struct, such as `Texture2D` for `Texture`.
    pub aliases: Vec<(String, String)>,
    /// Why a mentioned name cannot be used.
    pub problems: HashMap<String, String>,
}

struct Builder<'a> {
    h: &'a Header,
    alias: &'a str,
    pos: Pos,
    out: Imported,
    built: HashMap<String, Result<String, String>>,
}

impl Builder<'_> {
    /// Declares a struct (once) and returns its Oophaga name.
    fn structure(&mut self, key: &str) -> Result<String, String> {
        if let Some(r) = self.built.get(key) {
            return r.clone();
        }
        self.built.insert(key.to_string(), Err("holds itself".into()));
        let r = self.build_struct(key);
        self.built.insert(key.to_string(), r.clone());
        r
    }

    fn build_struct(&mut self, key: &str) -> Result<String, String> {
        let pos = self.pos;
        let short = self.h.public.get(key).cloned().or_else(|| key.strip_prefix("struct ").map(str::to_string));
        let short = short.ok_or("uses an unnamed struct")?;
        let fields = self.h.structs.get(key).and_then(Option::as_ref);
        let fields = fields.ok_or_else(|| format!("'{short}' is opaque, a union, or has bit fields"))?.clone();
        let name = format!("{}.{short}", self.alias);

        // Fixed arrays become numbered fields, which keeps the C layout.
        let mut flat = Vec::new();
        for (field, ty) in &fields {
            match ty {
                CType::Array(e, n) if *n > 0 && *n <= 64 => {
                    flat.extend((0..*n).map(|i| (format!("{field}_{i}"), (**e).clone())));
                }
                other => flat.push((field.clone(), other.clone())),
            }
        }
        let mut decls = Vec::new();
        for (field, ty) in &flat {
            let t = match ty {
                CType::Named(n) => te(*n, pos),
                CType::PlainChar => te("int8", pos),
                CType::Ptr(..) | CType::Callback(_) => te("pointer", pos),
                CType::Struct(k) => te(self.structure(k)?, pos),
                _ => return Err(format!("'{short}' has a field that cannot be represented")),
            };
            decls.push(VarDecl { name: field.clone(), ty: t, init: None, is_const: false, export: true, is_static: false, is_private: false, pos });
        }

        let mut params = Vec::new();
        let mut body = Vec::new();
        for (i, d) in decls.iter().enumerate() {
            let arg = format!("a{i}");
            let me = expr(ExprKind::SelfRef, pos);
            let target = expr(ExprKind::Field(Box::new(me), d.name.clone()), pos);
            let value = expr(ExprKind::Name(arg.clone()), pos);
            body.push(Stmt::Expr(expr(ExprKind::Assign(Box::new(target), None, Box::new(value)), pos)));
            params.push((arg, d.ty.clone(), pos));
        }
        let mut empty = func("new".into(), Vec::new(), te("void", pos), Some(Vec::new()), pos);
        let mut full = func("new".into(), params, te("void", pos), Some(body), pos);
        empty.export = true;
        full.export = true;
        self.out.types.push(TypeDecl {
            kind: Kind::Struct,
            name: name.clone(),
            generics: Vec::new(),
            extends: Vec::new(),
            fields: decls,
            methods: Vec::new(),
            ctors: if flat.is_empty() { vec![empty] } else { vec![empty, full] },
            dtor: None,
            values: Vec::new(),
            payloads: Vec::new(),
            export: true,
            pos,
        });
        Ok(name)
    }

    fn param(&mut self, ty: &CType) -> Result<TypeExpr, String> {
        let pos = self.pos;
        Ok(match ty {
            CType::Named(n) => te(*n, pos),
            CType::PlainChar => te("int8", pos),
            CType::Struct(k) => te(self.structure(k)?, pos),
            CType::Ptr(inner, is_const) => match &**inner {
                CType::PlainChar if *is_const => te("string", pos),
                CType::Named(n) if !matches!(*n, "uint8" | "int8" | "bool") => array_of(n, pos),
                _ => te("pointer", pos),
            },
            CType::Callback(Some(signature)) => {
                let (ret, params) = &**signature;
                let mut args = Vec::new();
                for p in params {
                    // Inside a callback, pointers stay pointers apart from text.
                    args.push(match p {
                        CType::Ptr(inner, true) if matches!(**inner, CType::PlainChar) => te("string", pos),
                        CType::Ptr(..) => te("pointer", pos),
                        CType::Callback(_) => return Err("takes a callback that itself takes a callback".into()),
                        other => self.param(other)?,
                    });
                }
                args.push(match ret {
                    CType::Void => te("void", pos),
                    CType::Ptr(..) => te("pointer", pos),
                    other => self.param(other)?,
                });
                let mut t = te("func", pos);
                t.args = args;
                t
            }
            CType::Callback(None) => return Err("takes a callback whose type cannot be read".into()),
            CType::Bad(why) => return Err((*why).into()),
            CType::Void | CType::Array(..) => return Err("has a parameter that cannot be represented".into()),
        })
    }

    fn function(&mut self, name: &str) -> Result<(), String> {
        let h = self.h;
        let f = &h.funcs[name];
        if f.variadic {
            return Err("takes a variable number of arguments".into());
        }
        if f.inline {
            return Err("is an inline function; wrap it in a small C file".into());
        }
        let pos = self.pos;
        let mut params = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            params.push((format!("a{i}"), self.param(p)?, pos));
        }
        let ret = match &f.ret {
            CType::Void => te("void", pos),
            CType::Ptr(inner, _) if matches!(**inner, CType::PlainChar) => te("string", pos),
            CType::Ptr(..) => te("pointer", pos),
            other => self.param(other)?,
        };
        self.out.externs.push(func(format!("{}.{name}", self.alias), params, ret, None, pos));
        Ok(())
    }

    fn constant(&mut self, name: &str, ty: TypeExpr, init: Expr) {
        let name = format!("{}.{name}", self.alias);
        self.out.globals.push(VarDecl { name, ty, init: Some(init), is_const: true, export: true, is_static: false, is_private: false, pos: self.pos });
    }

    fn literal(&self, n: Num) -> (TypeExpr, Expr) {
        let pos = self.pos;
        let int = |v: i128| {
            let magnitude = expr(ExprKind::Int(v.unsigned_abs() as u64), pos);
            if v < 0 {
                expr(ExprKind::Neg(Box::new(magnitude)), pos)
            } else {
                magnitude
            }
        };
        match n {
            Num::Int(v) => {
                let ty = if i32::try_from(v).is_ok() {
                    "int"
                } else if u32::try_from(v).is_ok() {
                    "uint"
                } else if i64::try_from(v).is_ok() {
                    "int64"
                } else {
                    "uint64"
                };
                (te(ty, pos), int(v))
            }
            Num::Float(v, single) => {
                let text = expr(ExprKind::Float(format!("{:?}", v.abs())), pos);
                let value = if v < 0.0 { expr(ExprKind::Neg(Box::new(text)), pos) } else { text };
                (te(if single { "float" } else { "double" }, pos), value)
            }
        }
    }

    /// A macro's expansion: a number, a string, or a struct literal.
    fn macro_value(&mut self, name: &str, t: &[String]) -> Result<(), String> {
        let h = self.h;
        let pos = self.pos;
        let cannot = || "is a macro that is not a simple constant".to_string();
        if t.len() == 1 && t[0].starts_with('"') {
            let text = &t[0][1..t[0].len() - 1];
            if text.contains('\\') {
                return Err(cannot());
            }
            let init = expr(ExprKind::Str(text.to_string()), pos);
            self.constant(name, te("string", pos), init);
            return Ok(());
        }
        if let Some(n) = evaluate(t, &h.enums) {
            let (ty, init) = self.literal(n);
            self.constant(name, ty, init);
            return Ok(());
        }
        // `(Color){ 1, 2, 3 }`, possibly wrapped in parentheses.
        let mut t = t;
        while t.len() > 2 && t[0] == "(" && skip_group(t, 0) == t.len() {
            t = &t[1..t.len() - 1];
        }
        let brace = t.iter().position(|s| s == "{").ok_or_else(cannot)?;
        if brace < 3 || t[0] != "(" || t[brace - 1] != ")" || t.last().map(String::as_str) != Some("}") {
            return Err(cannot());
        }
        let Some(CType::Struct(key)) = h.typedefs.get(&t[brace - 2]).cloned() else { return Err(cannot()) };
        let full = self.structure(&key)?;
        let kinds: Vec<TypeExpr> = self.out.types.iter().find(|d| d.name == full).ok_or_else(cannot)?.fields.iter().map(|f| f.ty.clone()).collect();
        let mut args = Vec::new();
        for (i, part) in t[brace + 1..t.len() - 1].split(|s| s == ",").enumerate() {
            let value = evaluate(part, &h.enums).ok_or_else(cannot)?;
            let kind = kinds.get(i).ok_or_else(cannot)?;
            // A whole number in a float field needs a decimal point.
            let value = match value {
                Num::Int(v) if kind.name == "float" || kind.name == "double" => Num::Float(v as f64, true),
                other => other,
            };
            args.push(self.literal(value).1);
        }
        if args.len() != kinds.len() {
            return Err(cannot());
        }
        let init = expr(ExprKind::New(te(full.clone(), pos), args), pos);
        self.constant(name, te(full, pos), init);
        Ok(())
    }
}

/// Reads `include` (`#include ...`) and builds the names in `used`.
pub fn import(include: &str, alias: &str, used: &BTreeSet<String>, pos: Pos) -> Res<Imported> {
    let h = match Header::read(include) {
        Ok(h) => h,
        Err(why) => return err(pos, format!("cannot read the C header: {why}")),
    };

    // Expand all mentioned macros in one preprocessor run.
    let macros: Vec<&String> = used.iter().filter(|n| h.macros.contains(*n) && !h.funcs.contains_key(*n)).collect();
    let mut expansions = HashMap::new();
    if !macros.is_empty() {
        let mut probe = include.to_string();
        for (i, name) in macros.iter().enumerate() {
            probe.push_str(&format!("oo_probe_{i} {name} oo_probe_end\n"));
        }
        let text = match run_cc(&["-E", "-P"], &probe) {
            Ok(t) => t,
            Err(why) => return err(pos, format!("cannot expand C macros: {why}")),
        };
        let t = strip(tokenize(&text));
        for (i, name) in macros.iter().enumerate() {
            let marker = format!("oo_probe_{i}");
            if let Some(a) = t.iter().position(|s| *s == marker) {
                if let Some(n) = t[a + 1..].iter().position(|s| s == "oo_probe_end") {
                    expansions.insert((*name).clone(), t[a + 1..a + 1 + n].to_vec());
                }
            }
        }
    }

    let mut b = Builder { h: &h, alias, pos, out: Imported::default(), built: HashMap::new() };
    // Constants first need their struct types, so order does not matter here.
    for name in used {
        let result = if h.funcs.contains_key(name) {
            b.function(name)
        } else if let Some(t) = expansions.get(name) {
            b.macro_value(name, t)
        } else if let Some(&v) = h.enums.get(name) {
            let (ty, init) = b.literal(Num::Int(v));
            b.constant(name, ty, init);
            Ok(())
        } else if let Some(CType::Struct(key)) = h.typedefs.get(name).cloned().or_else(|| {
            let key = format!("struct {name}");
            h.structs.contains_key(&key).then_some(CType::Struct(key))
        }) {
            b.structure(&key).map(|full| {
                let written = format!("{alias}.{name}");
                if written != full {
                    b.out.aliases.push((written, full));
                }
            })
        } else {
            Err(if h.function_macros.contains(name) {
                "is a macro that takes arguments; wrap it in a small C file".to_string()
            } else {
                "is not declared in the header".to_string()
            })
        };
        if let Err(why) = result {
            b.out.problems.insert(name.clone(), why);
        }
    }
    Ok(b.out)
}

/// Every name a header offers, for editor suggestions.
pub fn names(include: &str) -> Vec<String> {
    let Ok(h) = Header::read(include) else { return Vec::new() };
    let mut out: Vec<String> = h.funcs.keys().chain(h.enums.keys()).chain(h.macros.iter()).chain(h.public.values()).cloned().collect();
    out.retain(|n| !n.starts_with('_'));
    out.sort();
    out.dedup();
    out
}

/// The linker arguments for a header's library, if one can be found.
pub fn library(header: &str) -> Vec<String> {
    let path = std::path::Path::new(header);
    let stem = path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let folder = path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().to_lowercase());
    let mut names = vec![stem.clone(), stem.to_lowercase()];
    names.extend(folder);
    names.dedup();
    for name in &names {
        let found = Command::new("pkg-config").args(["--libs", "--static", name]).stderr(Stdio::null()).output();
        if let Ok(out) = found {
            if out.status.success() {
                return String::from_utf8_lossy(&out.stdout).split_whitespace().map(str::to_string).collect();
            }
        }
    }
    // Otherwise see whether a library of that name links.
    let probe = std::env::temp_dir().join(format!("oophaga-probe-{}", std::process::id()));
    for name in &names {
        let flag = format!("-l{name}");
        let cc = crate::c_compiler();
        let mut cmd = Command::new(&cc[0]);
        cmd.args(&cc[1..]);
        if let Ok(flags) = std::env::var("OOFLAGS") {
            cmd.args(flags.split_whitespace());
        }
        let child = cmd
            .args(["-x", "c", "-", "-o"])
            .arg(&probe)
            .arg(&flag)
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { break };
        let _ = child.stdin.take().expect("piped").write_all(b"int main(void){return 0;}");
        let ok = child.wait().map_or(false, |s| s.success());
        let _ = std::fs::remove_file(&probe);
        if ok {
            return vec![flag];
        }
    }
    Vec::new()
}

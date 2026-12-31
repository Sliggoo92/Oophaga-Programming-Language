//! Emits C. Every step of an expression goes into its own temporary, which
//! fixes evaluation order to left-to-right regardless of the C compiler.

use std::collections::HashSet;

use crate::ir::*;

const RUNTIME: &str = include_str!("../runtime/oophaga.h");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Managed memory, built as a shared library for a C program to load.
    Library,
    Managed,
    Embedded,
    BareMetal,
}

struct Gen<'a> {
    p: &'a Program,
    out: String,
    indent: usize,
    temps: u32,
    labels: u32,
    /// Deferred statements for each open block.
    defers: Vec<Vec<Stmt>>,
    /// For each open loop: its `continue` label and block depth.
    loops: Vec<(String, usize)>,
    /// Source file paths, when building for a debugger.
    debug: Option<&'a [String]>,
    /// The source line that generated code belongs to.
    at: Option<u32>,
    mapped: bool,
}

impl<'a> Gen<'a> {
    fn line(&mut self, s: &str) {
        if let Some(paths) = self.debug {
            if let Some(at) = self.at {
                let path = &paths[(at / 1_000_000) as usize];
                let path = path.replace('\\', "/").replace('"', "\\\"");
                let directive = format!("#line {} \"{path}\"\n", at % 1_000_000);
                self.out.push_str(&directive);
                self.mapped = true;
            } else if self.mapped {
                // Code the compiler adds does not belong to any source line.
                self.out.push_str("#line 1 \"<oophaga>\"\n");
                self.mapped = false;
            }
        }
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }
    fn open(&mut self, head: &str) {
        self.line(&format!("{head}{{"));
        self.indent += 1;
    }
    fn close(&mut self) {
        self.indent -= 1;
        self.line("}");
    }

    fn ctype(&self, t: Ty) -> String {
        let p = self.p;
        match p.types.kind(t) {
            TK::Void => "void".into(),
            TK::Bool => "bool".into(),
            TK::Char => "uint32_t".into(),
            TK::Str => "const char *".into(),
            TK::Int { bits, signed, .. } => format!("{}int{bits}_t", if *signed { "" } else { "u" }),
            TK::Float => "float".into(),
            TK::Double => "double".into(),
            TK::Decimal => "int64_t".into(),
            TK::Null => "void *".into(),
            TK::Nom(n) if p.structs.iter().any(|s| s.nom == *n && !s.is_class) => format!("S{n}"),
            TK::Nom(n) if p.enums.iter().any(|e| e.0 == *n) => "int32_t".into(),
            TK::Nom(_) => "void *".into(),
            TK::Array(..) => "oo_array *".into(),
            TK::Dict(..) => "oo_dict *".into(),
            TK::Opt(_) | TK::Result(..) => format!("T{t}"),
            TK::Pointer | TK::Fn(..) => "void *".into(),
        }
    }

    fn default(&self, t: Ty) -> String {
        let p = self.p;
        match p.types.kind(t) {
            TK::Bool => "false".into(),
            TK::Str => "\"\"".into(),
            TK::Nom(n) => {
                if let Some(e) = p.enums.iter().find(|e| e.0 == *n) {
                    format!("({})", e.1[0].1)
                } else if p.structs.iter().any(|s| s.nom == *n && !s.is_class) {
                    format!("def{n}()")
                } else {
                    "0".into()
                }
            }
            TK::Array(e, None) => format!("oo_array_new(sizeof({}), 0, false)", self.ctype(*e)),
            TK::Array(_, Some(_)) => format!("arr{t}()"),
            TK::Dict(k, v) => format!("oo_dict_new({}, sizeof({}))", *k == STR, self.ctype(*v)),
            TK::Opt(_) | TK::Result(..) => format!("((T{t}){{0}})"),
            _ => "0".into(),
        }
    }

    /// Replaces `{0}`, `@T<id>;` and `@default<id>` in a template, in one pass.
    fn fill(&self, template: &str, args: &[String]) -> String {
        let mut out = String::new();
        let mut rest = template;
        let number = |s: &str| -> (usize, usize) {
            let len = s.bytes().take_while(u8::is_ascii_digit).count();
            (s[..len].parse().unwrap_or(usize::MAX), len)
        };
        while let Some(c) = rest.chars().next() {
            if let Some(tail) = rest.strip_prefix("@default") {
                let (t, len) = number(tail);
                out.push_str(&self.default(t));
                rest = &tail[len..];
            } else if let Some(tail) = rest.strip_prefix("@T") {
                let (t, len) = number(tail);
                out.push_str(&self.ctype(t));
                rest = &tail[len + 1..];
            } else {
                if c == '{' {
                    let (i, len) = number(&rest[1..]);
                    if i < args.len() && rest[1 + len..].starts_with('}') {
                        out.push_str(&args[i]);
                        rest = &rest[len + 2..];
                        continue;
                    }
                }
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        out
    }

    fn temp(&mut self, t: Ty, value: &str) -> String {
        self.temps += 1;
        let name = format!("t{}", self.temps);
        let c = self.ctype(t);
        self.line(&format!("{c} {name} = {value};"));
        name
    }

    fn key(&self, dict: Ty, value: &str) -> String {
        match self.p.types.kind(dict) {
            TK::Dict(k, _) if *k == STR => format!("(uint64_t)(uintptr_t){value}"),
            _ => format!("(uint64_t){value}"),
        }
    }

    /// Evaluates the parts of a place and returns it as a C lvalue. The final
    /// lookup happens where the text is used, after anything in between.
    fn place(&mut self, place: &Place, ty: Ty) -> String {
        match place {
            Place::Var(n) => n.clone(),
            Place::ObjField(object, n, field) => {
                let o = self.expr(object);
                format!("((struct S{n} *){o})->{field}")
            }
            Place::Field(base, field) => {
                // The base is a struct, whose own type is not needed for its lvalue.
                let b = self.place(base, VOID);
                format!("{b}.{field}")
            }
            Place::Deref(name, _) => format!("(*{name})"),
            Place::Index(array, index, at) => {
                let a = self.expr(array);
                let i = self.expr(index);
                let elem = match self.p.types.kind(array.ty) {
                    TK::Array(e, _) => *e,
                    _ => ty,
                };
                format!("(*({} *)oo_array_at({a}, (int64_t){i}, {at}))", self.ctype(elem))
            }
            Place::Entry { dict, key, insert, line } => {
                let d = self.expr(dict);
                let k = self.expr(key);
                let value = match self.p.types.kind(dict.ty) {
                    TK::Dict(_, v) => *v,
                    _ => ty,
                };
                let k = self.key(dict.ty, &k);
                format!("(*({} *)oo_dict_slot({d}, {k}, {insert}, {line}))", self.ctype(value))
            }
            Place::Temp(value) => self.expr(value),
        }
    }

    /// Emits the work for `e` and returns a C expression holding its value.
    fn expr(&mut self, e: &Expr) -> String {
        let t = e.ty;
        match &e.kind {
            E::Lit(s) => self.fill(s, &[]),
            E::Load(place) => {
                let lv = self.place(place, t);
                self.temp(t, &lv)
            }
            E::Addr(place) => {
                let lv = self.place(place, t);
                self.temps += 1;
                let name = format!("t{}", self.temps);
                let c = self.ctype(t);
                self.line(&format!("{c} *{name} = &{lv};"));
                name
            }
            E::Op(template, args) => {
                let vals: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                let code = self.fill(template, &vals);
                if t == VOID {
                    self.line(&format!("{code};"));
                    String::new()
                } else {
                    self.temp(t, &code)
                }
            }
            E::And(a, b) | E::Or(a, b) => {
                let a = self.expr(a);
                let r = self.temp(t, &a);
                let not = if matches!(e.kind, E::And(..)) { "" } else { "!" };
                self.open(&format!("if ({not}{r}) "));
                let b = self.expr(b);
                self.line(&format!("{r} = {b};"));
                self.close();
                r
            }
            E::Cond(c, a, b) => {
                let c = self.expr(c);
                self.temps += 1;
                let r = format!("t{}", self.temps);
                let ct = self.ctype(t);
                self.line(&format!("{ct} {r};"));
                self.open(&format!("if ({c}) "));
                let a = self.expr(a);
                self.line(&format!("{r} = {a};"));
                self.close();
                self.open("else ");
                let b = self.expr(b);
                self.line(&format!("{r} = {b};"));
                self.close();
                r
            }
            E::Chain(operands, steps) => {
                let r = self.temp(BOOL, "false");
                let mut left = self.expr(&operands[0]);
                for (i, step) in steps.iter().enumerate() {
                    let right = self.expr(&operands[i + 1]);
                    let test = self.fill(step, &[left, right.clone()]);
                    self.line(&format!("{r} = {test};"));
                    if i + 1 < steps.len() {
                        self.open(&format!("if ({r}) "));
                    }
                    left = right;
                }
                for _ in 1..steps.len() {
                    self.close();
                }
                r
            }
            E::Assign { place, op, value } => {
                let lv = self.place(place, t);
                let old = op.as_ref().map(|_| self.temp(t, &lv));
                let mut v = self.expr(value);
                if let (Some(op), Some(old)) = (op, old) {
                    let code = self.fill(op, &[old, v]);
                    v = self.temp(t, &code);
                }
                let v = self.temp(t, &v);
                self.line(&format!("{lv} = {v};"));
                v
            }
            E::SetProp { object, get, set, op, value } => {
                let o = self.expr(object);
                let old = match (op, get) {
                    (Some(_), Some(get)) => Some(self.temp(t, &format!("{get}({o})"))),
                    _ => None,
                };
                let mut v = self.expr(value);
                if let (Some(op), Some(old)) = (op, old) {
                    let code = self.fill(op, &[old, v]);
                    v = self.temp(t, &code);
                }
                self.line(&format!("{set}({o}, {v});"));
                v
            }
            E::Closure(function, captured) => {
                let values: Vec<String> = captured.iter().map(|c| self.expr(c)).collect();
                let env = self.temp(t, &format!("oo_alloc(sizeof(struct env_{function}))"));
                self.line(&format!("((struct env_{function} *){env})->code = (void *){function};"));
                for (i, v) in values.iter().enumerate() {
                    self.line(&format!("((struct env_{function} *){env})->c{i} = {v};"));
                }
                env
            }
            E::Apply(f, args) => {
                let f_value = self.expr(f);
                let params = match self.p.types.kind(f.ty) {
                    TK::Fn(p, _) => p.clone(),
                    _ => unreachable!("checked"),
                };
                let mut types = vec!["void *".to_string()];
                types.extend(params.iter().map(|&p| self.ctype(p)));
                let mut vals = vec![f_value.clone()];
                vals.extend(args.iter().map(|a| self.expr(a)));
                let ret = self.ctype(t);
                let call = format!("(({ret} (*)({}))*(void **){f_value})({})", types.join(", "), vals.join(", "));
                if t == VOID {
                    self.line(&format!("{call};"));
                    String::new()
                } else {
                    self.temp(t, &call)
                }
            }
            E::Variant { nom, tag, args } => {
                let values: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                let v = self.temp(t, &format!("oo_new_obj(sizeof(struct E{nom}_{tag}), {tag})"));
                for (i, value) in values.iter().enumerate() {
                    self.line(&format!("((struct E{nom}_{tag} *){v})->c{i} = {value};"));
                }
                v
            }
            E::List(items) => {
                let (elem, fixed) = match self.p.types.kind(t) {
                    TK::Array(el, n) => (*el, n.is_some()),
                    _ => unreachable!("checked"),
                };
                let ce = self.ctype(elem);
                let a = self.temp(t, &format!("oo_array_new(sizeof({ce}), {}, {fixed})", items.len()));
                for (i, item) in items.iter().enumerate() {
                    let v = self.expr(item);
                    self.line(&format!("(({ce} *){a}->data)[{i}] = {v};"));
                }
                a
            }
            E::Map(pairs) => {
                let value = match self.p.types.kind(t) {
                    TK::Dict(_, v) => *v,
                    _ => unreachable!("checked"),
                };
                let init = self.default(t);
                let d = self.temp(t, &init);
                let cv = self.ctype(value);
                for (k, v) in pairs {
                    let k = self.expr(k);
                    let v = self.expr(v);
                    let k = self.key(t, &k);
                    self.line(&format!("*({cv} *)oo_dict_slot({d}, {k}, true, 0) = {v};"));
                }
                d
            }
            E::New { alloc, ctor, by_value, args } => {
                let mut vals: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                let obj = self.temp(t, &format!("{alloc}()"));
                vals.insert(0, if *by_value { format!("&{obj}") } else { obj.clone() });
                self.line(&format!("{ctor}({});", vals.join(", ")));
                obj
            }
        }
    }

    fn block(&mut self, body: &[Stmt]) {
        self.defers.push(Vec::new());
        for s in body {
            match s {
                Stmt::Defer(inner) => self.defers.last_mut().expect("block").push((**inner).clone()),
                _ => self.stmt(s),
            }
        }
        self.run_defers(self.defers.len() - 1);
        self.defers.pop();
    }

    /// Runs what is deferred in blocks at `depth` and deeper, newest first.
    fn run_defers(&mut self, depth: usize) {
        let pending: Vec<Stmt> = self.defers[depth..].iter().rev().flat_map(|b| b.iter().rev().cloned()).collect();
        for s in &pending {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(name, t, value) => {
                let v = match value {
                    Some(e) => self.expr(e),
                    None => self.default(*t),
                };
                let c = self.ctype(*t);
                self.line(&format!("{c} {name} = {v};"));
            }
            Stmt::Expr(e) => {
                self.expr(e);
            }
            Stmt::Block(b) => {
                self.open("");
                self.block(b);
                self.close();
            }
            Stmt::If(c, a, b) => {
                let c = self.expr(c);
                self.open(&format!("if ({c}) "));
                self.block(a);
                self.close();
                if !b.is_empty() {
                    self.open("else ");
                    self.block(b);
                    self.close();
                }
            }
            Stmt::Loop { head, body, tail, .. } => {
                self.labels += 1;
                let label = format!("next{}", self.labels);
                self.open("for (;;) ");
                for s in head {
                    self.stmt(s);
                }
                self.loops.push((label.clone(), self.defers.len()));
                self.open("");
                self.block(body);
                self.close();
                self.loops.pop();
                self.line(&format!("{label}: ;"));
                for s in tail {
                    self.stmt(s);
                }
                self.close();
            }
            Stmt::ExitIf(c) => {
                let c = self.expr(c);
                self.line(&format!("if ({c}) break;"));
            }
            Stmt::Break => {
                let depth = self.loops.last().expect("in a loop").1;
                self.run_defers(depth);
                self.line("break;");
            }
            Stmt::Continue => {
                let (label, depth) = self.loops.last().expect("in a loop").clone();
                self.run_defers(depth);
                self.line(&format!("goto {label};"));
            }
            Stmt::Return(value) => {
                let v = value.as_ref().map(|e| self.expr(e));
                if !self.defers.is_empty() {
                    self.run_defers(0);
                }
                match v {
                    Some(v) if !v.is_empty() => self.line(&format!("return {v};")),
                    _ => self.line("return;"),
                }
            }
            Stmt::Defer(_) => {}
            Stmt::Line(at) => self.at = Some(*at),
        }
    }

    /// The C side of a type in an `extern` declaration.
    fn extern_type(&self, t: Ty) -> String {
        match self.p.types.kind(t) {
            TK::Array(e, _) => format!("{} *", self.ctype(*e)),
            TK::Fn(..) => format!("oo_cb{t}"),
            _ => self.ctype(t),
        }
    }

    fn signature(&self, f: &Func) -> String {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|(n, t)| {
                let c = self.ctype(*t);
                format!("{c} {n}")
            })
            .collect();
        let params = if params.is_empty() { "void".into() } else { params.join(", ") };
        format!("static {} {}({params})", self.ctype(f.ret), f.name)
    }

    /// Defines a value type after everything it holds by value.
    fn value_type(&mut self, t: Ty, done: &mut HashSet<Ty>) {
        let p = self.p;
        let inner: Vec<Ty> = match p.types.kind(t) {
            TK::Opt(a) => vec![*a],
            TK::Result(a, b) => vec![*a, *b],
            TK::Nom(n) => match p.structs.iter().find(|s| s.nom == *n && !s.is_class) {
                Some(s) => s.fields.iter().map(|f| f.1).collect(),
                None => return,
            },
            _ => return,
        };
        if !done.insert(t) {
            return;
        }
        for &i in &inner {
            self.value_type(i, done);
        }
        match p.types.kind(t) {
            TK::Opt(a) => {
                let c = self.ctype(*a);
                self.line(&format!("struct T{t} {{ bool has; {c} v; }};"));
            }
            TK::Result(a, b) => {
                let v = if *a == VOID { "uint8_t".into() } else { self.ctype(*a) };
                let e = self.ctype(*b);
                self.line(&format!("struct T{t} {{ bool ok; {v} v; {e} e; }};"));
            }
            TK::Nom(n) => self.struct_body(*n),
            _ => {}
        }
    }

    fn struct_body(&mut self, n: usize) {
        let p = self.p;
        let s = p.structs.iter().find(|s| s.nom == n).expect("struct");
        self.open(&format!("struct S{n} "));
        if s.is_class {
            self.line("oo_obj head;");
        } else if s.fields.is_empty() {
            self.line("char empty;");
        }
        for (name, t) in &s.fields {
            let c = self.ctype(*t);
            self.line(&format!("{c} {name};"));
        }
        self.indent -= 1;
        self.line("};");
    }
}

fn local_names<'a>(body: &'a [Stmt], out: &mut Vec<&'a str>) {
    for s in body {
        match s {
            Stmt::Let(name, ..) => out.push(name),
            Stmt::Block(b) => local_names(b, out),
            Stmt::If(_, a, b) => {
                local_names(a, out);
                local_names(b, out);
            }
            Stmt::Loop { head, body, tail, .. } => {
                local_names(head, out);
                local_names(body, out);
                local_names(tail, out);
            }
            Stmt::Defer(s) => local_names(std::slice::from_ref(&**s), out),
            _ => {}
        }
    }
}

/// Gives locals their own names back (`v7_total` to `total`) so a debugger
/// shows what was written. Names that could clash in C keep their number.
fn readable_names(code: &str, f: &Func) -> String {
    const TAKEN: &[&str] = &[
        "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else", "enum", "extern",
        "float", "for", "goto", "if", "inline", "int", "long", "register", "restrict", "return", "short", "signed",
        "sizeof", "static", "struct", "switch", "typedef", "union", "unsigned", "void", "volatile", "while", "bool",
        "true", "false", "stdin", "stdout", "stderr", "errno", "offsetof", "alloca", "complex", "self", "asm",
        "typeof", "unix", "linux", "near", "far",
    ];
    let plain = |v: &str| v.strip_prefix('v').and_then(|r| r.split_once('_')).filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit())).map(|x| x.1.to_string());
    let mut names: Vec<&str> = f.params.iter().map(|p| p.0.trim_start_matches('*')).collect();
    local_names(&f.body, &mut names);
    names.sort_unstable();
    names.dedup();
    let mut count = std::collections::HashMap::new();
    for n in names.iter().filter_map(|n| plain(n)) {
        *count.entry(n).or_insert(0) += 1;
    }
    let generated = |n: &str| {
        let head = n.trim_end_matches(|c: char| c.is_ascii_digit());
        head.len() < n.len() && ["t", "next", "def", "new", "arr", "S", "T", "E", "c", "a", "virt", "lambda", "ctor", "dtor", "fn", "ext", "g", "v", "keys", "values", "end", "list", "index", "subject"].contains(&head)
            || n.starts_with("oo") || n.starts_with("__")
    };
    let rename: std::collections::HashMap<&str, String> = names
        .iter()
        .filter_map(|v| {
            let n = plain(v)?;
            (count[&n] == 1 && !TAKEN.contains(&n.as_str()) && !generated(&n)).then_some((*v, n))
        })
        .collect();

    let mut out = String::with_capacity(code.len());
    let mut chars = code.char_indices().peekable();
    let mut quoted = false;
    while let Some((i, c)) = chars.next() {
        if quoted {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next().map(|x| x.1));
            } else if c == '"' {
                quoted = false;
            }
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let mut end = i + 1;
            while chars.peek().map_or(false, |&(_, c)| c.is_ascii_alphanumeric() || c == '_') {
                end = chars.next().expect("peeked").0 + 1;
            }
            let word = &code[i..end];
            out.push_str(rename.get(word).map_or(word, String::as_str));
        } else {
            quoted = c == '"';
            out.push(c);
        }
    }
    out
}

/// Generates one C file from a checked program.
pub fn emit<'a>(p: &'a Program, profile: Profile, debug: Option<&'a [String]>) -> String {
    let mut g = Gen { p, out: String::new(), indent: 0, temps: 0, labels: 0, defers: Vec::new(), loops: Vec::new(), debug, at: None, mapped: false };
    g.line(match profile {
        Profile::Library => "#define OO_PROFILE_MANAGED\n#define OO_LIBRARY",
        Profile::Managed => "#define OO_PROFILE_MANAGED",
        Profile::Embedded => "#define OO_PROFILE_EMBEDDED",
        Profile::BareMetal => "#define OO_PROFILE_BARE",
    });
    let files: Vec<String> = p
        .files
        .iter()
        .map(|f| format!("\"{}\"", f.bytes().map(|b| if b.is_ascii_alphanumeric() || b"._- /".contains(&b) { (b as char).to_string() } else { format!("\\{b:03o}") }).collect::<String>()))
        .collect();
    g.line(&format!("static const char *const oo_files[] = {{ {} }};", files.join(", ")));
    // Only programs that use threads or sockets pull in those parts.
    let text = format!("{:?}{:?}", p.funcs.iter().map(|f| &f.body).collect::<Vec<_>>(), p.init);
    let threads = text.contains("oo_thread_") || text.contains("oo_chan_");
    if threads {
        g.line("#define OO_USE_THREADS");
    }
    if text.contains("oo_net_") {
        g.line("#define OO_USE_NET");
    }
    g.line(&format!("#define OO_ROOTS {}", p.globals.len().max(1)));
    g.out.push_str(RUNTIME);

    for s in &p.structs {
        g.line(&format!("typedef struct S{n} S{n};", n = s.nom));
    }
    let values: Vec<Ty> = (0..p.types.list.len()).filter(|&t| matches!(p.types.list[t], TK::Opt(_) | TK::Result(..))).collect();
    for &t in &values {
        g.line(&format!("typedef struct T{t} T{t};"));
    }
    let mut done = HashSet::new();
    for t in 0..p.types.list.len() {
        g.value_type(t, &mut done);
    }
    for s in p.structs.iter().filter(|s| s.is_class) {
        g.struct_body(s.nom);
    }
    for (name, t) in &p.globals {
        let c = g.ctype(*t);
        g.line(&format!("static OO_TLS {c} {name};"));
    }

    for e in &p.tagged {
        for (tag, types) in e.payloads.iter().enumerate() {
            g.open(&format!("struct E{}_{tag} ", e.nom));
            g.line("oo_obj head;");
            for (i, t) in types.iter().enumerate() {
                let c = g.ctype(*t);
                g.line(&format!("{c} c{i};"));
            }
            g.indent -= 1;
            g.line("};");
        }
        g.open(&format!("OO_FN const char *oo_enum{}(int32_t v) ", e.nom));
        for (tag, name) in e.names.iter().enumerate() {
            g.line(&format!("if (v == {tag}) return \"{name}\";"));
        }
        g.line("return \"?\";");
        g.close();
    }
    for (n, passes) in &p.type_tests {
        g.open(&format!("OO_FN bool oo_is{n}(const void *o) "));
        g.line("if (!o) return false;");
        let tests: Vec<String> = passes.iter().map(|id| format!("((const oo_obj *)o)->id == {id}")).collect();
        let test = if tests.is_empty() { "false".into() } else { tests.join(" || ") };
        g.line(&format!("return {test};"));
        g.close();
    }

    // What each function value captures.
    for (f, types) in &p.closures {
        g.open(&format!("struct env_{f} "));
        g.line("void *code;");
        for (i, t) in types.iter().enumerate() {
            let c = g.ctype(*t);
            g.line(&format!("{c} c{i};"));
        }
        g.indent -= 1;
        g.line("};");
    }

    // Function pointer types that C functions take.
    let mut declared = HashSet::new();
    for &t in p.externs.iter().flat_map(|x| &x.params) {
        if let TK::Fn(params, ret) = p.types.kind(t) {
            if declared.insert(t) {
                let list: Vec<String> = params.iter().map(|&a| g.ctype(a)).collect();
                let list = if list.is_empty() { "void".into() } else { list.join(", ") };
                let ret = g.ctype(*ret);
                g.line(&format!("typedef {ret} (*oo_cb{t})({list});"));
            }
        }
    }

    // C functions, declared under private names so they cannot clash with headers.
    for x in &p.externs {
        let raw: Vec<String> = x.params.iter().map(|&t| g.extern_type(t)).collect();
        let raw = if raw.is_empty() { "void".into() } else { raw.join(", ") };
        let ret = g.extern_type(x.ret);
        g.line(&format!("extern {ret} raw_{}({raw}) __asm__(OO_SYMBOL(\"{}\"));", x.name, x.symbol));
        let params: Vec<String> = x
            .params
            .iter()
            .enumerate()
            .map(|(i, &t)| match p.types.kind(t) {
                TK::Fn(..) => format!("oo_cb{t} a{i}"),
                _ => format!("{} a{i}", g.ctype(t)),
            })
            .collect();
        let pass: Vec<String> = x
            .params
            .iter()
            .enumerate()
            .map(|(i, &t)| match p.types.kind(t) {
                TK::Array(e, _) => format!("a{i} ? ({} *)a{i}->data : 0", g.ctype(*e)),
                _ => format!("a{i}"),
            })
            .collect();
        let params = if params.is_empty() { "void".into() } else { params.join(", ") };
        let outer = g.ctype(x.ret);
        g.open(&format!("OO_FN {outer} {}({params}) ", x.name));
        let call = format!("raw_{}({})", x.name, pass.join(", "));
        match x.ret {
            VOID => g.line(&format!("{call};")),
            STR => g.line(&format!("return oo_from_c({call});")),
            _ => g.line(&format!("return {call};")),
        }
        g.close();
    }

    // Prototypes, then helpers, then bodies.
    for f in &p.funcs {
        let sig = g.signature(f);
        g.line(&format!("{sig};"));
    }
    // Plain C functions that call into Oophaga, for C to hold on to.
    for (code, params, ret) in &p.callbacks {
        let list: Vec<String> = params.iter().enumerate().map(|(i, &t)| format!("{} a{i}", g.ctype(t))).collect();
        let list = if list.is_empty() { "void".into() } else { list.join(", ") };
        let pass: String = params
            .iter()
            .enumerate()
            .map(|(i, &t)| if t == STR { format!(", oo_from_c(a{i})") } else { format!(", a{i}") })
            .collect();
        let result = g.ctype(*ret);
        g.open(&format!("static {result} cb_{code}({list}) "));
        g.line("char *saved = oo_enter_callback();");
        if *ret == VOID {
            g.line(&format!("{code}(0{pass});"));
            g.line("oo_leave_callback(saved);");
        } else {
            g.line(&format!("{result} r = {code}(0{pass});"));
            g.line("oo_leave_callback(saved);");
            g.line("return r;");
        }
        g.close();
    }
    for d in &p.dispatch {
        let ps: String = d.params.iter().map(|&t| format!(", {}", g.ctype(t))).collect();
        let ret = g.ctype(d.ret);
        g.line(&format!("static {ret} {}(void *{ps});", d.name));
    }
    for s in p.structs.iter().filter(|s| !s.is_class) {
        g.line(&format!("static S{n} def{n}(void);", n = s.nom));
    }
    for t in 0..p.types.list.len() {
        if matches!(p.types.list[t], TK::Array(_, Some(_))) {
            g.line(&format!("OO_FN oo_array *arr{t}(void);"));
        }
    }
    for (n, values) in &p.enums {
        g.open(&format!("OO_FN const char *oo_enum{n}(int32_t v) "));
        for (name, v) in values {
            g.line(&format!("if (v == {v}) return \"{name}\";"));
        }
        g.line("return \"?\";");
        g.close();
    }
    for t in 0..p.types.list.len() {
        match p.types.list[t] {
            TK::Array(e, Some(n)) => {
                let (c, d) = (g.ctype(e), g.default(e));
                g.open(&format!("OO_FN oo_array *arr{t}(void) "));
                g.line(&format!("oo_array *a = oo_array_new(sizeof({c}), {n}, true);"));
                g.line(&format!("for (int64_t i = 0; i < {n}; i++) (({c} *)a->data)[i] = {d};"));
                g.line("return a;");
                g.close();
            }
            TK::Dict(k, v) => {
                for (which, el) in [("keys", k), ("values", v)] {
                    let c = g.ctype(el);
                    g.open(&format!("OO_FN oo_array *{which}{t}(const oo_dict *d, int at) "));
                    g.line("oo_nn(d, at);");
                    g.line(&format!("oo_array *a = oo_array_new(sizeof({c}), d->keys->len - d->dead, false);"));
                    let get = if which == "values" {
                        format!("*({c} *)((void **)d->vals->data)[i]")
                    } else if el == STR {
                        "(const char *)(uintptr_t)((uint64_t *)d->keys->data)[i]".into()
                    } else {
                        format!("({c})((uint64_t *)d->keys->data)[i]")
                    };
                    g.line(&format!("for (int64_t i = 0, w = 0; i < d->keys->len; i++) if (((void **)d->vals->data)[i]) (({c} *)a->data)[w++] = {get};"));
                    g.line("return a;");
                    g.close();
                }
            }
            _ => {}
        }
    }
    for s in p.structs.iter().filter(|s| !s.is_class) {
        let n = s.nom;
        g.open(&format!("static S{n} def{n}(void) "));
        g.line(&format!("S{n} v = new{n}();"));
        if let Some(c) = &s.zero_ctor {
            g.line(&format!("{c}(&v);"));
        }
        g.line("return v;");
        g.close();
    }
    for d in &p.dispatch {
        let ps: String = d.params.iter().enumerate().map(|(i, &t)| format!(", {} a{i}", g.ctype(t))).collect();
        let pass: String = (0..d.params.len()).map(|i| format!(", a{i}")).collect();
        let ret = g.ctype(d.ret);
        g.open(&format!("static {ret} {}(void *self{ps}) ", d.name));
        g.open("switch (((oo_obj *)self)->id) ");
        for (n, f) in &d.cases {
            if d.ret == VOID {
                g.line(&format!("case {n}: {f}(self{pass}); return;"));
            } else {
                g.line(&format!("case {n}: return {f}(self{pass});"));
            }
        }
        g.close();
        g.line("oo_fail(\"no such method\", 0);");
        g.close();
    }
    g.open("OO_FN void oo_dispose(void *self, int at) ");
    g.line("oo_obj *o = oo_nn(self, at);");
    g.line("if (o->gone) return;");
    g.line("o->gone = true;");
    for (n, chain) in p.dtors.iter().filter(|d| !d.1.is_empty()) {
        let calls: String = chain.iter().map(|c| format!("{c}(self); ")).collect();
        g.line(&format!("if (o->id == {n}) {{ {calls}}}"));
    }
    g.close();

    // `oo_dispose` is used by bodies, so declare it ahead of them.
    for f in &p.funcs {
        g.line("");
        let start = g.out.len();
        g.at = f.body.iter().find_map(|s| match s {
            Stmt::Line(at) => Some(*at),
            _ => None,
        });
        let sig = g.signature(f);
        g.open(&format!("{sig} "));
        // Constructors and functions written by the user can recurse.
        g.line("oo_stack_check();");
        g.block(&f.body);
        // The checker proved every path returns; this only quiets the C compiler.
        if f.ret != VOID {
            g.line("__builtin_unreachable();");
        }
        g.close();
        g.at = None;
        if g.debug.is_some() {
            let renamed = readable_names(&g.out[start..], f);
            g.out.replace_range(start.., &renamed);
        }
    }

    // Every thread gets its own copy of the globals, set up the same way.
    g.line("");
    g.open("static void oo_setup(void) ");
    for (name, _) in &p.globals {
        g.line(&format!("oo_root(&{name}, sizeof {name});"));
    }
    for (name, t) in &p.globals {
        let d = g.default(*t);
        g.line(&format!("{name} = {d};"));
    }
    g.defers.push(Vec::new());
    for s in &p.init {
        g.stmt(s);
    }
    g.defers.pop();
    g.close();
    g.line("");
    g.open("static __attribute__((noinline)) int oo_program(void) ");
    g.line("oo_setup();");
    let (main, returns) = &p.main;
    if *returns {
        g.line(&format!("return (int){main}();"));
    } else {
        g.line(&format!("{main}();"));
        g.line("return 0;");
    }
    g.close();
    match profile {
        Profile::BareMetal => g.line("int oophaga_main(void) { oo_stack_base = __builtin_frame_address(0); return oo_program(); }"),
        Profile::Library => {
            // The host calls this once; it runs `main`.
            g.open("void oophaga_library_init(void) ");
            g.line("char *saved = oo_enter_callback();");
            g.line("oo_program();");
            g.line("fflush(stdout);");
            g.line("oo_leave_callback(saved);");
            g.close();
        }
        Profile::Managed => {
            g.line("int main(int argc, char **argv) { oo_argc = argc; oo_argv = argv; oo_stack_base = __builtin_frame_address(0); return oo_program(); }")
        }
        Profile::Embedded => g.line("int main(int argc, char **argv) { oo_argc = argc; oo_argv = argv; oo_stack_base = __builtin_frame_address(0); return oo_program(); }"),
    }
    // `oo_dispose` is defined before the bodies but calls destructors, which
    // are declared with the other prototypes above.
    g.out
}

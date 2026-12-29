//! Name resolution, type checking and lowering to the IR.

mod decls;
mod expr;
mod library;
mod stmt;

use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast;
use crate::diag::{err, Error, Pos, Res};
use crate::ir::{self, *};

pub const RESERVED: &[&str] = &["print", "assert", "Dictionary", "Option", "Result", "Error", "Exception"];

#[derive(Clone)]
pub struct Field {
    pub name: String,
    pub cname: String,
    pub ty: Ty,
    pub export: bool,
    pub private: bool,
    pub owner: usize,
    pub is_const: bool,
}

#[derive(Clone)]
pub struct Method {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub cname: String,
    pub export: bool,
    pub private: bool,
    pub owner: usize,
    pub has_body: bool,
    pub is_static: bool,
}

/// One concrete class, struct, interface or enum. Generic types get one per use.
pub struct Nom {
    pub decl: usize,
    pub env: HashMap<String, Ty>,
    pub ty: Ty,
    pub name: String,
    pub kind: ast::Kind,
    pub parent: Option<usize>,
    pub ifaces: Vec<usize>,
    pub fields: Vec<Field>,
    pub statics: Vec<Field>,
    pub methods: Vec<Method>,
    pub ctors: Vec<Method>,
    pub values: Vec<(String, i64)>,
    /// Empty unless this is an enum that carries data.
    pub payloads: Vec<Vec<Ty>>,
    /// 0 = not filled, 1 = filling, 2 = done.
    pub state: u8,
}

#[derive(Clone)]
pub struct Global {
    pub cname: String,
    pub ty: Ty,
    pub export: bool,
    pub file: u32,
    pub is_const: bool,
}

#[derive(Clone)]
pub struct Local {
    pub cname: String,
    pub ty: Ty,
    pub readonly: Option<&'static str>,
}

/// Where the code being checked lives.
#[derive(Clone)]
pub struct Ctx {
    pub file: u32,
    pub env: HashMap<String, Ty>,
    pub class: Option<usize>,
    pub has_self: bool,
    pub in_ctor: bool,
    pub ret: Ty,
    pub scopes: Vec<HashMap<String, Local>>,
    pub loops: u32,
    pub in_defer: bool,
    /// Inside a lambda: the surrounding locals, and those it has used.
    pub outer: HashMap<String, Local>,
    pub captures: Vec<(String, String, Ty)>,
}

impl Ctx {
    pub fn new(file: u32) -> Ctx {
        Ctx {
            file,
            env: HashMap::new(),
            class: None,
            has_self: false,
            in_ctor: false,
            ret: VOID,
            scopes: vec![HashMap::new()],
            loops: 0,
            in_defer: false,
            outer: HashMap::new(),
            captures: Vec::new(),
        }
    }
}

pub struct Checker<'a> {
    pub ast: &'a ast::Program,
    pub t: Types,
    pub noms: Vec<Nom>,
    pub instances: HashMap<(usize, Vec<Ty>), usize>,
    pub decl_names: HashMap<String, usize>,
    pub funcs: HashMap<String, Vec<(Method, u32)>>,
    pub globals: HashMap<String, Global>,
    pub builtin_errors: Vec<usize>,
    /// Types whose bodies still need checking.
    pub queue: VecDeque<usize>,
    /// Generic functions by name, their instances, and instances awaiting a check.
    pub templates: HashMap<String, usize>,
    pub func_instances: HashMap<(usize, Vec<Ty>), Method>,
    pub func_queue: VecDeque<(usize, Method, HashMap<String, Ty>)>,
    pub out: Vec<ir::Func>,
    pub statics: Vec<(String, Ty)>,
    pub static_init: Vec<ir::Stmt>,
    pub dispatch: HashMap<(String, Vec<Ty>, Ty), usize>,
    pub dispatchers: Vec<Dispatch>,
    pub next_id: u32,
    pub errors: Vec<Error>,
    pub callbacks: Vec<(String, Vec<Ty>, Ty)>,
    /// Types named by `is` or `as`.
    pub tested: HashSet<usize>,
    pub externs: Vec<Extern>,
    pub closures: Vec<(String, Vec<Ty>)>,
    /// Named functions already wrapped as values.
    pub thunks: HashSet<String>,
}

impl<'a> Checker<'a> {
    pub fn id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn show(&self, t: Ty) -> String {
        if let Some((n, _)) = PRIMITIVES.iter().find(|(_, id)| *id == t) {
            return n.to_string();
        }
        match self.t.kind(t).clone() {
            TK::Null => "null".into(),
            TK::Nom(n) => self.noms[n].name.clone(),
            TK::Array(e, None) => format!("{}[]", self.show(e)),
            TK::Array(e, Some(n)) => format!("{}[{n}]", self.show(e)),
            TK::Dict(k, v) => format!("Dictionary<{}, {}>", self.show(k), self.show(v)),
            TK::Opt(a) => format!("{}?", self.show(a)),
            TK::Result(a, b) => format!("Result<{}, {}>", self.show(a), self.show(b)),
            TK::Pointer => "pointer".into(),
            TK::Fn(p, r) => {
                let p: Vec<String> = p.iter().map(|&t| self.show(t)).collect();
                format!("func({}) -> {}", p.join(", "), self.show(r))
            }
            _ => "?".into(),
        }
    }

    pub fn opt(&mut self, inner: Ty, pos: Pos) -> Res<Ty> {
        if inner == VOID || matches!(self.t.kind(inner), TK::Opt(_)) {
            return err(pos, format!("'{}' cannot be optional", self.show(inner)));
        }
        Ok(self.t.intern(TK::Opt(inner)))
    }

    /// Turns a written type into a type id, creating generic instances as needed.
    pub fn resolve(&mut self, te: &ast::TypeExpr, ctx: &Ctx) -> Res<Ty> {
        let pos = te.pos;
        let mut args = Vec::new();
        for a in &te.args {
            args.push(self.resolve(a, ctx)?);
        }
        let want = |n: usize| {
            if args.len() == n {
                Ok(())
            } else {
                err(pos, format!("'{}' takes {n} type argument(s)", te.name))
            }
        };
        let mut t = if te.name == "()" {
            args[0]
        } else if te.name == "func" {
            let ret = args.pop().expect("parser adds a return type");
            if args.contains(&VOID) {
                return err(pos, "a parameter cannot have type 'void'");
            }
            self.t.intern(TK::Fn(args.clone(), ret))
        } else if let Some(&t) = ctx.env.get(&te.name) {
            want(0)?;
            t
        } else if let Some((_, t)) = PRIMITIVES.iter().find(|(n, _)| *n == te.name) {
            want(0)?;
            *t
        } else {
            match te.name.as_str() {
                "Dictionary" => {
                    want(2)?;
                    let (k, v) = (args[0], args[1]);
                    let ok = self.t.is_int(k)
                        || matches!(k, STR | CHAR | BOOL)
                        || matches!(self.t.kind(k), TK::Nom(n) if self.noms[*n].kind == ast::Kind::Enum && self.noms[*n].payloads.is_empty());
                    if !ok || v == VOID {
                        return err(pos, "dictionary keys must be integers, 'char', 'string', 'bool' or an enum");
                    }
                    self.t.intern(TK::Dict(k, v))
                }
                "Option" => {
                    want(1)?;
                    self.opt(args[0], pos)?
                }
                "Result" => {
                    want(2)?;
                    if args[1] == VOID {
                        return err(pos, "the error type cannot be 'void'");
                    }
                    self.t.intern(TK::Result(args[0], args[1]))
                }
                "Error" | "Exception" => {
                    want(0)?;
                    let n = self.builtin_errors[usize::from(te.name == "Exception")];
                    self.noms[n].ty
                }
                written => {
                    let written = &self.unalias(written, ctx.file);
                    let name = &self.qualify(&self.decl_names, written, ctx.file);
                    let Some(&d) = self.decl_names.get(name) else {
                        if let Some(why) = self.ast.c_problems.get(written.as_str()) {
                            return err(pos, format!("'{written}' {why}"));
                        }
                        return err(pos, format!("unknown type '{name}'"));
                    };
                    let ast = self.ast;
                    let decl = &ast.types[d];
                    self.visible(decl.pos.file, decl.export, ctx.file, name, pos)?;
                    want(decl.generics.len())?;
                    if args.contains(&VOID) {
                        return err(pos, "'void' cannot be a type argument");
                    }
                    let n = self.instance(d, args.clone(), pos)?;
                    self.noms[n].ty
                }
            }
        };
        // `int[3][4]` is 3 rows of 4, so each run of brackets is applied from the right.
        let mut i = 0;
        while i < te.suffix.len() {
            let mut end = i + 1;
            if matches!(te.suffix[i], ast::Suffix::Array(_)) {
                while end < te.suffix.len() && matches!(te.suffix[end], ast::Suffix::Array(_)) {
                    end += 1;
                }
            }
            break_group(self, &mut t, &te.suffix[i..end], pos)?;
            i = end;
        }
        Ok(t)
    }

    pub fn visible(&self, decl_file: u32, export: bool, from: u32, name: &str, pos: Pos) -> Res<()> {
        if decl_file == from {
            return Ok(());
        }
        if !export {
            return err(pos, format!("'{name}' is private to its file (mark it 'export')"));
        }
        if !self.ast.imports[from as usize].contains(&decl_file) {
            return err(pos, format!("'{name}' is in a file that is not imported here"));
        }
        Ok(())
    }
}

fn break_group(c: &mut Checker, t: &mut Ty, group: &[ast::Suffix], pos: Pos) -> Res<()> {
    for s in group.iter().rev() {
        match s {
            ast::Suffix::Optional => *t = c.opt(*t, pos)?,
            ast::Suffix::Array(n) => {
                if *t == VOID {
                    return err(pos, "an array cannot hold 'void'");
                }
                if n.map_or(false, |n| n > 10_000_000) {
                    return err(pos, "fixed array is too large");
                }
                *t = c.t.intern(TK::Array(*t, *n));
            }
        }
    }
    Ok(())
}

pub fn check(program: &ast::Program, files: Vec<String>, hosted: bool, managed: bool) -> Result<ir::Program, Vec<Error>> {
    let mut c = Checker {
        ast: program,
        t: Types::new(),
        noms: Vec::new(),
        instances: HashMap::new(),
        decl_names: HashMap::new(),
        funcs: HashMap::new(),
        globals: HashMap::new(),
        builtin_errors: Vec::new(),
        queue: VecDeque::new(),
        templates: HashMap::new(),
        func_instances: HashMap::new(),
        func_queue: VecDeque::new(),
        out: Vec::new(),
        statics: Vec::new(),
        static_init: Vec::new(),
        dispatch: HashMap::new(),
        dispatchers: Vec::new(),
        next_id: 0,
        errors: Vec::new(),
        callbacks: Vec::new(),
        tested: HashSet::new(),
        externs: Vec::new(),
        closures: Vec::new(),
        thunks: HashSet::new(),
    };
    let checked = c.program();
    // Show problems in the order they appear.
    c.errors.sort_by_key(|e| (e.pos.file, e.pos.line, e.pos.col));
    let main = match checked {
        Ok(m) if c.errors.is_empty() => m,
        Ok(_) => return Err(c.errors),
        Err(e) => {
            c.errors.push(e);
            return Err(c.errors);
        }
    };

    // Value types may not contain themselves.
    for (i, n) in c.noms.iter().enumerate() {
        if n.kind == ast::Kind::Struct && c.contains(n.ty, i, &mut HashSet::new(), true) {
            let pos = program.types[n.decl].pos;
            return Err(vec![Error { pos, msg: format!("struct '{}' contains itself", n.name) }]);
        }
    }
    let unsupported = match (hosted, managed) {
        (false, _) => c.needs_host(),
        (true, false) if c.uses("oo_thread_") || c.uses("oo_chan_") => Some("threads need"),
        _ => None,
    };
    if let Some(what) = unsupported {
        let pos = Pos { file: 0, line: 1, col: 1 };
        let profile = if what == "threads need" { "the managed profile" } else { "the managed or embedded profile" };
        let verb = if what == "threads need" { "" } else { " needs" };
        return Err(vec![Error { pos, msg: format!("{what}{verb} {profile}") }]);
    }

    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut tagged = Vec::new();
    let mut dtors = Vec::new();
    for (i, n) in c.noms.iter().enumerate() {
        match n.kind {
            ast::Kind::Class | ast::Kind::Struct => {
                let is_class = n.kind == ast::Kind::Class;
                let fields = c.layout(i).into_iter().map(|f| (f.cname, f.ty)).collect();
                let zero_ctor = n.ctors.iter().find(|m| m.params.is_empty()).map(|m| m.cname.clone());
                structs.push(StructDef { nom: i, is_class, fields, zero_ctor });
            }
            ast::Kind::Enum if !n.payloads.is_empty() => tagged.push(Tagged {
                nom: i,
                names: n.values.iter().map(|v| v.0.clone()).collect(),
                payloads: n.payloads.clone(),
            }),
            ast::Kind::Enum => enums.push((i, n.values.clone())),
            ast::Kind::Interface => {}
        }
        if n.kind == ast::Kind::Class {
            let mut chain = Vec::new();
            let mut cur = Some(i);
            while let Some(k) = cur {
                let nom = &c.noms[k];
                if program.types.get(nom.decl).map_or(false, |d| d.dtor.is_some()) {
                    chain.push(format!("dtor{k}"));
                }
                cur = nom.parent;
            }
            dtors.push((i, chain));
        }
    }
    c.fill_dispatch();
    let mut type_tests = Vec::new();
    for &t in &c.tested {
        let passes = (0..c.noms.len()).filter(|&n| c.noms[n].kind == ast::Kind::Class && c.is_sub(n, t).is_some()).collect();
        type_tests.push((t, passes));
    }
    type_tests.sort_unstable();

    let globals = c
        .statics
        .iter()
        .cloned()
        .chain(program.globals.iter().map(|g| {
            let g = &c.globals[&g.name];
            (g.cname.clone(), g.ty)
        }))
        .collect();
    Ok(ir::Program {
        types: c.t,
        callbacks: c.callbacks,
        tagged,
        type_tests,
        externs: c.externs,
        closures: c.closures,
        structs,
        enums,
        globals,
        init: c.static_init,
        funcs: c.out,
        dispatch: c.dispatchers,
        dtors,
        files,
        main,
    })
}

impl<'a> Checker<'a> {
    fn contains(&self, t: Ty, target: usize, seen: &mut HashSet<Ty>, root: bool) -> bool {
        match self.t.kind(t) {
            TK::Nom(n) if self.noms[*n].kind == ast::Kind::Struct => {
                if *n == target && !root {
                    return true;
                }
                seen.insert(t) && self.noms[*n].fields.iter().any(|f| self.contains(f.ty, target, seen, false))
            }
            TK::Opt(a) => self.contains(*a, target, seen, false),
            TK::Result(a, b) => self.contains(*a, target, seen, false) || self.contains(*b, target, seen, false),
            // Fixed arrays build their elements immediately, so they count too.
            TK::Array(e, Some(n)) if *n > 0 => self.contains(*e, target, seen, false),
            _ => false,
        }
    }

    /// Something used that a device without a C library cannot do.
    fn needs_host(&self) -> Option<&'static str> {
        const HOSTED: &[(&str, &str)] = &[
            ("oo_print_f32", "printing floating-point values"),
            ("oo_print_f64", "printing floating-point values"),
            ("oo_str_f32", "turning floating-point values into text"),
            ("oo_str_f64", "turning floating-point values into text"),
            ("oo_str_places", "formatting floating-point values"),
            ("oo_parse_f64", "'parseDouble'"),
            ("oo_read_line", "'readLine'"),
            ("oo_read_file", "'readFile'"),
            ("oo_write_file", "file writing"),
            ("oo_file_exists", "'fileExists'"),
            ("oo_delete_file", "'deleteFile'"),
            ("oo_args", "'args'"),
            ("oo_net_", "networking"),
            ("oo_thread_", "threads"),
            ("oo_chan_", "channels"),
        ];
        HOSTED.iter().find(|h| self.uses(h.0)).map(|h| h.1)
    }

    fn uses(&self, runtime_call: &str) -> bool {
        // Skip text inside user string literals, which are escaped and quoted.
        let text = format!("{:?}{:?}", self.out.iter().map(|f| &f.body).collect::<Vec<_>>(), self.static_init);
        text.contains(&format!("\"{runtime_call}")) || text.contains(&format!(" {runtime_call}"))
    }

    /// The name as seen from `file`: its own namespace first.
    pub fn qualify<V>(&self, map: &HashMap<String, V>, name: &str, file: u32) -> String {
        let ns = &self.ast.namespaces[file as usize];
        if !ns.is_empty() && !name.contains('.') {
            let full = format!("{ns}.{name}");
            if map.contains_key(&full) {
                return full;
            }
        }
        name.to_string()
    }

    /// Swaps an `import ... as` name for what it stands for.
    pub fn unalias(&self, name: &str, file: u32) -> String {
        if let Some(full) = self.ast.type_aliases.get(name) {
            return full.clone();
        }
        match name.split_once('.') {
            Some((head, rest)) => match self.ast.renames[file as usize].get(head) {
                Some(ns) if ns.is_empty() => rest.to_string(),
                Some(ns) => format!("{ns}.{rest}"),
                None => name.to_string(),
            },
            None => name.to_string(),
        }
    }

    /// The file that declares a type.
    pub fn file_of(&self, n: usize) -> u32 {
        self.ast.types.get(self.noms[n].decl).map_or(u32::MAX, |d| d.pos.file)
    }

    /// An enum whose values carry data, held by reference.
    pub fn is_tagged(&self, t: Ty) -> bool {
        matches!(self.t.kind(t), TK::Nom(n) if !self.noms[*n].payloads.is_empty())
    }

    pub fn is_namespace(&self, name: &str) -> bool {
        self.ast.namespaces.iter().any(|n| n == name)
    }
}

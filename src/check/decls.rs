//! Declarations: types, members, constructors, inheritance and dispatch.

use super::*;

impl<'a> Checker<'a> {
    pub fn instance(&mut self, decl: usize, args: Vec<Ty>, pos: Pos) -> Res<usize> {
        if let Some(&n) = self.instances.get(&(decl, args.clone())) {
            return Ok(n);
        }
        if self.noms.len() > 2000 {
            return err(pos, "too many generic instances (is a generic type expanding forever?)");
        }
        let ast = self.ast;
        let d = &ast.types[decl];
        let env = d.generics.iter().cloned().zip(args.iter().copied()).collect();
        let name = if args.is_empty() {
            d.name.clone()
        } else {
            let list: Vec<String> = args.iter().map(|&a| self.show(a)).collect();
            format!("{}<{}>", d.name, list.join(", "))
        };
        let n = self.add_nom(decl, env, name, d.kind);
        self.instances.insert((decl, args), n);
        self.queue.push_back(n);
        Ok(n)
    }

    fn add_nom(&mut self, decl: usize, env: HashMap<String, Ty>, name: String, kind: ast::Kind) -> usize {
        let n = self.noms.len();
        let ty = self.t.intern(TK::Nom(n));
        self.noms.push(Nom {
            decl,
            env,
            ty,
            name,
            kind,
            parent: None,
            ifaces: Vec::new(),
            fields: Vec::new(),
            statics: Vec::new(),
            methods: Vec::new(),
            ctors: Vec::new(),
            values: Vec::new(),
            payloads: Vec::new(),
            state: 0,
        });
        n
    }

    pub fn member_ctx(&self, n: usize, has_self: bool) -> Ctx {
        let nom = &self.noms[n];
        let file = self.ast.types.get(nom.decl).map_or(0, |d| d.pos.file);
        let mut ctx = Ctx::new(file);
        ctx.env = nom.env.clone();
        ctx.class = Some(n);
        ctx.has_self = has_self;
        ctx
    }

    /// Resolves a type's parents, fields and signatures, parents first.
    pub fn ensure(&mut self, n: usize) -> Res<()> {
        let ast = self.ast;
        let Some(d) = ast.types.get(self.noms[n].decl) else { return Ok(()) };
        match self.noms[n].state {
            2 => return Ok(()),
            1 => return err(d.pos, format!("'{}' inherits from itself", d.name)),
            _ => self.noms[n].state = 1,
        }
        let ctx = self.member_ctx(n, false);

        if d.kind == ast::Kind::Enum {
            let mut next = 0i64;
            for (name, value, pos) in &d.values {
                let v = value.unwrap_or(next);
                if v > i32::MAX as i64 || self.noms[n].values.iter().any(|(a, b)| a == name || *b == v) {
                    return err(*pos, "duplicate or out-of-range enum value");
                }
                self.noms[n].values.push((name.clone(), v));
                next = v + 1;
            }
            if d.payloads.iter().any(|p| !p.is_empty()) {
                if let Some((_, _, pos)) = d.values.iter().find(|v| v.1.is_some()) {
                    return err(*pos, "an enum that carries data cannot also set numbers");
                }
                for (types, (_, _, pos)) in d.payloads.iter().zip(&d.values) {
                    let mut resolved = Vec::new();
                    for te in types {
                        let t = self.resolve(te, &ctx)?;
                        if t == VOID {
                            return err(*pos, "an enum value cannot carry 'void'");
                        }
                        resolved.push(t);
                    }
                    self.noms[n].payloads.push(resolved);
                }
            }
        }

        for te in &d.extends {
            let t = self.resolve(te, &ctx)?;
            let TK::Nom(p) = *self.t.kind(t) else {
                return err(te.pos, "only classes and interfaces can be extended");
            };
            self.ensure(p)?;
            match (d.kind, self.noms[p].kind) {
                (ast::Kind::Class, ast::Kind::Class) if self.noms[n].parent.is_none() => self.noms[n].parent = Some(p),
                (ast::Kind::Class, ast::Kind::Class) => return err(te.pos, "a class can extend only one class"),
                (ast::Kind::Class | ast::Kind::Interface, ast::Kind::Interface) => self.noms[n].ifaces.push(p),
                _ => return err(te.pos, format!("'{}' cannot extend '{}'", d.name, self.noms[p].name)),
            }
        }

        let mut seen = HashSet::new();
        for f in &d.fields {
            let ty = self.resolve(&f.ty, &ctx)?;
            if ty == VOID {
                return err(f.pos, "a field cannot have type 'void'");
            }
            let inherited = self.noms[n].parent.map_or(false, |p| {
                self.layout(p)
                    .iter()
                    .any(|x| x.name == f.name && !x.private && (x.export || self.file_of(x.owner) == ctx.file))
            });
            if !seen.insert(f.name.clone()) || inherited {
                return err(f.pos, format!("'{}' is already declared", f.name));
            }
            if f.is_static && !d.generics.is_empty() {
                return err(f.pos, "generic types cannot have static members yet");
            }
            let cname = format!("m{}_{}", self.id(), f.name);
            let field = Field { name: f.name.clone(), cname, ty, export: f.export, private: f.is_private, owner: n, is_const: f.is_const };
            if f.is_static {
                self.statics.push((field.cname.clone(), ty));
                self.noms[n].statics.push(field);
            } else {
                self.noms[n].fields.push(field);
            }
        }

        for f in &d.methods {
            if f.is_static && !d.generics.is_empty() {
                return err(f.pos, "generic types cannot have static members yet");
            }
            let mut params = Vec::new();
            for (_, te, pos) in &f.params {
                let t = self.resolve(te, &ctx)?;
                if t == VOID {
                    return err(*pos, "a parameter cannot have type 'void'");
                }
                params.push(t);
            }
            // A setter's second entry only records the property's type.
            if f.name.starts_with("set.") {
                if params[0] != params[1] {
                    return err(f.pos, "the value of 'set' must have the property's type");
                }
                params.truncate(1);
            }
            let ret = self.resolve(&f.ret, &ctx)?;
            let short = f.name.rsplit('.').next().unwrap_or("");
            if short == "dispose" {
                return err(f.pos, "'dispose' is built in; put cleanup in the destructor");
            }
            if seen.contains(short) && !f.name.contains('.') || self.noms[n].fields.iter().any(|x| x.name == short) {
                return err(f.pos, format!("'{short}' is already a field"));
            }
            if self.noms[n].methods.iter().any(|m| m.name == f.name && m.params == params) {
                return err(f.pos, format!("'{short}' is already defined with these parameters (return type alone cannot overload)"));
            }
            let cname = format!("fn{}_{}", self.id(), short);
            let mut m = Method {
                name: f.name.clone(),
                params,
                ret,
                cname,
                export: f.export,
                private: f.is_private,
                owner: n,
                has_body: f.body.is_some(),
                is_static: f.is_static,
            };
            // Compare with what is inherited.
            let inherited: Vec<Method> = self
                .inherited(n, &m.name)
                .into_iter()
                .filter(|b| b.params == m.params)
                .collect();
            if let Some(base) = inherited.first() {
                if base.private || !base.export && self.file_of(base.owner) != ctx.file {
                    return err(f.pos, format!("'{short}' is private in a parent class and cannot be redeclared"));
                }
                if !f.is_override {
                    return err(f.pos, format!("'{short}' replaces an inherited method, so mark it 'override'"));
                }
                if inherited.iter().any(|b| b.ret != m.ret || b.is_static) {
                    return err(f.pos, format!("'{short}' must have the same return type as the method it overrides"));
                }
                m.export |= base.export;
            } else if f.is_override {
                return err(f.pos, format!("nothing to override for '{short}'"));
            }
            self.noms[n].methods.push(m);
        }

        if d.kind == ast::Kind::Class || d.kind == ast::Kind::Struct {
            for f in &d.ctors {
                let mut params = Vec::new();
                for (_, te, pos) in &f.params {
                    let t = self.resolve(te, &ctx)?;
                    if t == VOID {
                        return err(*pos, "a parameter cannot have type 'void'");
                    }
                    params.push(t);
                }
                if self.noms[n].ctors.iter().any(|m| m.params == params) {
                    return err(f.pos, "a constructor with these parameters already exists");
                }
                let cname = format!("ctor{}", self.id());
                let m = self.ctor_entry(n, params, cname, f.export);
                self.noms[n].ctors.push(m);
                self.noms[n].ctors.last_mut().expect("just added").private = f.is_private;
            }
            if d.ctors.is_empty() {
                let cname = format!("ctor{}", self.id());
                let m = self.ctor_entry(n, Vec::new(), cname, d.export);
                self.noms[n].ctors.push(m);
            }
        }
        self.noms[n].state = 2;
        Ok(())
    }

    fn ctor_entry(&self, owner: usize, params: Vec<Ty>, cname: String, export: bool) -> Method {
        Method { name: "new".into(), params, ret: VOID, cname, export, private: false, owner, has_body: true, is_static: false }
    }

    /// All instance fields, parents first.
    pub fn layout(&self, n: usize) -> Vec<Field> {
        let mut out = self.noms[n].parent.map_or_else(Vec::new, |p| self.layout(p));
        out.extend(self.noms[n].fields.iter().cloned());
        out
    }

    fn inherited(&self, n: usize, name: &str) -> Vec<Method> {
        let nom = &self.noms[n];
        nom.parent
            .iter()
            .chain(nom.ifaces.iter())
            .flat_map(|&p| self.methods(p, name))
            .collect()
    }

    /// Methods called `name`, nearest first, one per parameter list.
    pub fn methods(&self, n: usize, name: &str) -> Vec<Method> {
        let mut out: Vec<Method> = self.noms[n].methods.iter().filter(|m| m.name == name).cloned().collect();
        for m in self.inherited(n, name) {
            match out.iter().position(|x| x.params == m.params) {
                None => out.push(m),
                // An interface default fills in for a signature without a body.
                Some(i) if !out[i].has_body && m.has_body => out[i] = m,
                _ => {}
            }
        }
        out
    }

    fn method_names(&self, n: usize, out: &mut Vec<String>) {
        for m in &self.noms[n].methods {
            if !out.contains(&m.name) {
                out.push(m.name.clone());
            }
        }
        for &p in self.noms[n].parent.iter().chain(self.noms[n].ifaces.iter()) {
            self.method_names(p, out);
        }
    }

    /// The dispatcher for a public method signature.
    pub fn dispatcher(&mut self, m: &Method) -> String {
        let key = (m.name.clone(), m.params.clone(), m.ret);
        if let Some(&i) = self.dispatch.get(&key) {
            return self.dispatchers[i].name.clone();
        }
        let name = format!("virt{}", self.dispatchers.len());
        self.dispatch.insert(key, self.dispatchers.len());
        self.dispatchers.push(Dispatch { name: name.clone(), params: m.params.clone(), ret: m.ret, cases: Vec::new() });
        name
    }

    pub fn fill_dispatch(&mut self) {
        let keys: Vec<_> = self.dispatch.iter().map(|(k, &i)| (k.clone(), i)).collect();
        for ((name, params, ret), i) in keys {
            for n in 0..self.noms.len() {
                if self.noms[n].kind != ast::Kind::Class {
                    continue;
                }
                let found = self
                    .methods(n, &name)
                    .into_iter()
                    .find(|m| m.params == params && m.ret == ret && m.has_body && !m.private && !m.is_static);
                if let Some(m) = found {
                    self.dispatchers[i].cases.push((n, m.cname));
                }
            }
        }
    }

    /// Every method a class promises must have exactly one body.
    fn check_complete(&mut self, n: usize) -> Res<()> {
        let pos = self.ast.types[self.noms[n].decl].pos;
        let mut names = Vec::new();
        self.method_names(n, &mut names);
        for name in names {
            for m in self.methods(n, &name) {
                if !m.has_body {
                    let short = name.rsplit('.').next().unwrap_or(&name);
                    return err(pos, format!("'{}' does not implement '{short}'", self.noms[n].name));
                }
                // Two different defaults for one signature must be overridden.
                if self.noms[m.owner].kind == ast::Kind::Interface && m.owner != n {
                    let mut owners = HashSet::new();
                    self.defaults(n, &name, &m.params, &mut owners);
                    let related = |a: usize, b: usize| self.is_sub(a, b).is_some() || self.is_sub(b, a).is_some();
                    let v: Vec<usize> = owners.into_iter().collect();
                    if v.iter().any(|&a| v.iter().any(|&b| !related(a, b))) {
                        return err(pos, format!("'{}' gets two defaults for '{name}'; override it", self.noms[n].name));
                    }
                }
            }
        }
        Ok(())
    }

    fn defaults(&self, n: usize, name: &str, params: &[Ty], out: &mut HashSet<usize>) {
        let nom = &self.noms[n];
        if nom.methods.iter().any(|m| m.name == name && m.params == params && m.has_body) {
            out.insert(n);
            return;
        }
        for &p in nom.parent.iter().chain(nom.ifaces.iter()) {
            self.defaults(p, name, params, out);
        }
    }

    /// Steps from `a` up to `b` if `a` is `b` or inherits from it.
    pub fn is_sub(&self, a: usize, b: usize) -> Option<u32> {
        if a == b {
            return Some(0);
        }
        let nom = &self.noms[a];
        nom.parent
            .iter()
            .chain(nom.ifaces.iter())
            .filter_map(|&p| self.is_sub(p, b))
            .min()
            .map(|d| d + 1)
    }

    // ---- whole program ----

    pub fn program(&mut self) -> Res<(String, bool)> {
        let ast = self.ast;
        let start = Pos { file: 0, line: 1, col: 1 };

        let mut used: HashSet<&str> = RESERVED.iter().copied().chain(PRIMITIVES.iter().map(|p| p.0)).collect();
        for (i, d) in ast.types.iter().enumerate() {
            if !used.insert(&d.name) {
                return err(d.pos, format!("'{}' is reserved or already declared", d.name));
            }
            self.decl_names.insert(d.name.clone(), i);
        }
        for f in &ast.funcs {
            if RESERVED.contains(&f.name.as_str()) || self.decl_names.contains_key(&f.name) {
                return err(f.pos, format!("'{}' is reserved or already declared", f.name));
            }
        }

        // `Error` and `Exception`: ordinary classes with a `message`.
        for name in ["Error", "Exception"] {
            let n = self.add_nom(usize::MAX, HashMap::new(), name.into(), ast::Kind::Class);
            self.noms[n].state = 2;
            self.noms[n].fields.push(Field {
                name: "message".into(),
                cname: "message".into(),
                ty: STR,
                export: true,
                private: false,
                owner: n,
                is_const: false,
            });
            let cname = format!("ctor_builtin{n}");
            let ctor = self.ctor_entry(n, vec![STR], cname.clone(), true);
            self.noms[n].ctors.push(ctor);
            let ty = self.noms[n].ty;
            self.builtin_errors.push(n);
            let target = Place::ObjField(Expr { ty, kind: E::Lit("self".into()) }, n, "message".into());
            let assign = E::Assign { place: Box::new(target), op: None, value: Box::new(Expr { ty: STR, kind: E::Lit("msg".into()) }) };
            self.out.push(ir::Func {
                name: cname,
                params: vec![("self".into(), ty), ("msg".into(), STR)],
                ret: VOID,
                body: vec![ir::Stmt::Expr(Expr { ty: STR, kind: assign })],
            });
            self.alloc_func(n);
        }

        // Non-generic types are checked even if unused.
        for (i, d) in ast.types.iter().enumerate() {
            if d.generics.is_empty() {
                self.instance(i, Vec::new(), d.pos)?;
            }
        }

        let mut free = Vec::new();
        for (i, f) in ast.funcs.iter().enumerate() {
            if !f.generics.is_empty() {
                let clash = ast.funcs.iter().filter(|g| g.name == f.name).count() > 1;
                if clash || f.name == "main" {
                    return err(f.pos, format!("generic function '{}' cannot be overloaded or be 'main'", f.name));
                }
                self.templates.insert(f.name.clone(), i);
            }
        }
        for f in &ast.funcs {
            if !f.generics.is_empty() {
                continue;
            }
            let ctx = Ctx::new(f.pos.file);
            let mut params = Vec::new();
            for (_, te, pos) in &f.params {
                let t = self.resolve(te, &ctx)?;
                if t == VOID {
                    return err(*pos, "a parameter cannot have type 'void'");
                }
                params.push(t);
            }
            let ret = self.resolve(&f.ret, &ctx)?;
            let cname = format!("fn{}_{}", self.id(), f.name.replace('.', "_"));
            let m = Method { name: f.name.clone(), params, ret, cname, export: f.export, private: false, owner: 0, has_body: true, is_static: true };
            let list = self.funcs.entry(f.name.clone()).or_default();
            if list.iter().any(|(x, _)| x.params == m.params) {
                return err(f.pos, format!("'{}' is already defined with these parameters (return type alone cannot overload)", f.name));
            }
            list.push((m.clone(), f.pos.file));
            free.push(m);
        }

        for f in &ast.externs {
            self.extern_func(f)?;
        }

        for g in &ast.globals {
            let ctx = Ctx::new(g.pos.file);
            let ty = self.resolve(&g.ty, &ctx)?;
            if ty == VOID {
                return err(g.pos, "a variable cannot have type 'void'");
            }
            let taken = self.funcs.contains_key(&g.name)
                || self.decl_names.contains_key(&g.name)
                || RESERVED.contains(&g.name.as_str());
            let cname = format!("g{}_{}", self.id(), g.name.replace('.', "_"));
            let global = Global { cname, ty, export: g.export, file: g.pos.file, is_const: g.is_const };
            if taken || self.globals.insert(g.name.clone(), global).is_some() {
                return err(g.pos, format!("'{}' is reserved or already declared", g.name));
            }
        }

        self.drain()?;

        // Initializers: static fields first, then globals in load order.
        for n in 0..self.noms.len() {
            let Some(d) = ast.types.get(self.noms[n].decl) else { continue };
            for f in d.fields.iter().filter(|f| f.is_static) {
                let field = self.noms[n].statics.iter().find(|x| x.name == f.name).expect("static").clone();
                if let Some(init) = &f.init {
                    let mut ctx = self.member_ctx(n, false);
                    match self.require(init, field.ty, &mut ctx) {
                        Ok(value) => self.static_init.push(assign_stmt(Place::Var(field.cname), value)),
                        Err(e) => self.errors.push(e),
                    }
                }
            }
        }
        for g in &ast.globals {
            let global = self.globals[&g.name].clone();
            let mut ctx = Ctx::new(g.pos.file);
            if let Some(init) = &g.init {
                match self.require(init, global.ty, &mut ctx) {
                    Ok(value) => self.static_init.push(assign_stmt(Place::Var(global.cname), value)),
                    Err(e) => self.errors.push(e),
                }
            } else if matches!(self.t.kind(global.ty), TK::Result(..)) {
                return err(g.pos, "a 'Result' variable needs a value");
            }
        }

        for (f, m) in ast.funcs.iter().filter(|f| f.generics.is_empty()).zip(free) {
            let ctx = Ctx::new(f.pos.file);
            if let Err(e) = self.function(f, &m, ctx, None) {
                self.errors.push(e);
            }
        }
        self.drain()?;
        if !self.errors.is_empty() {
            return Ok((String::new(), false));
        }

        let main = self.funcs.get("main").map(Vec::as_slice);
        match main {
            Some([(m, 0)]) if m.params.is_empty() && (m.ret == VOID || m.ret == INT) => {
                Ok((m.cname.clone(), m.ret == INT))
            }
            Some(_) => err(start, "'main' must be in the main file, take no parameters, return 'void' or 'int', and not be overloaded"),
            None => err(start, "no 'main' function found"),
        }
    }

    /// Types that have the same shape in C.
    fn c_compatible(&self, t: Ty, field: bool) -> bool {
        match self.t.kind(t) {
            TK::Bool | TK::Char | TK::Str | TK::Int { .. } | TK::Float | TK::Double | TK::Decimal | TK::Pointer => true,
            TK::Nom(n) if self.noms[*n].kind == ast::Kind::Struct => {
                let _ = field;
                self.noms[*n].fields.iter().all(|f| self.c_compatible(f.ty, true))
            }
            TK::Nom(n) => self.noms[*n].kind == ast::Kind::Enum && self.noms[*n].payloads.is_empty(),
            _ => false,
        }
    }

    /// Fills in a type's fields without checking any code, which must wait
    /// until every global and function has been declared.
    fn ensure_value(&mut self, t: Ty) -> Res<()> {
        if let TK::Nom(n) = *self.t.kind(t) {
            self.ensure(n)?;
            for f in self.noms[n].fields.clone() {
                self.ensure_value(f.ty)?;
            }
        }
        Ok(())
    }

    fn extern_func(&mut self, f: &ast::Func) -> Res<()> {
        let ctx = Ctx::new(f.pos.file);
        // The C symbol is the name without any namespace.
        let symbol = f.name.rsplit('.').next().expect("a name").to_string();
        let mut params = Vec::new();
        for (_, te, pos) in &f.params {
            let t = self.resolve(te, &ctx)?;
            self.ensure_value(t)?;
            let buffer = matches!(self.t.kind(t), TK::Array(e, _) if self.t.is_numeric(*e));
            if let TK::Fn(inner, out) = self.t.kind(t).clone() {
                for &x in inner.iter().chain((out != VOID).then_some(&out)) {
                    self.ensure_value(x)?;
                }
                let fine = inner.iter().all(|&x| self.c_compatible(x, false))
                    && (out == VOID || out != STR && self.c_compatible(out, false));
                if !fine {
                    return err(*pos, "a C callback may use numbers, pointers and structs, take strings, but not return them");
                }
            } else if !buffer && !self.c_compatible(t, false) {
                return err(*pos, format!("'{}' cannot be passed to C", self.show(t)));
            }
            params.push(t);
        }
        let ret = self.resolve(&f.ret, &ctx)?;
        self.ensure_value(ret)?;
        if ret != VOID && !self.c_compatible(ret, false) {
            return err(f.pos, format!("'{}' cannot be returned from C", self.show(ret)));
        }
        if self.funcs.contains_key(&f.name) || self.templates.contains_key(&f.name) || self.decl_names.contains_key(&f.name) {
            return err(f.pos, format!("'{}' is already declared (C functions cannot be overloaded)", f.name));
        }
        let cname = format!("ext{}_{symbol}", self.id());
        let m = Method { name: f.name.clone(), params: params.clone(), ret, cname: cname.clone(), export: f.export, private: false, owner: 0, has_body: true, is_static: true };
        self.funcs.insert(f.name.clone(), vec![(m, f.pos.file)]);
        self.externs.push(Extern { name: cname, symbol, params, ret });
        Ok(())
    }

    fn drain(&mut self) -> Res<()> {
        loop {
            if let Some(n) = self.queue.pop_front() {
                self.ensure(n)?;
                if let Err(e) = self.bodies(n) {
                    self.errors.push(e);
                }
            } else if let Some((i, m, env)) = self.func_queue.pop_front() {
                let ast = self.ast;
                let mut ctx = Ctx::new(ast.funcs[i].pos.file);
                ctx.env = env;
                if let Err(e) = self.function(&ast.funcs[i], &m, ctx, None) {
                    self.errors.push(e);
                }
            } else {
                return Ok(());
            }
        }
    }

    /// The version of a generic function for these type arguments.
    pub fn func_instance(&mut self, i: usize, args: Vec<Ty>, pos: Pos) -> Res<Method> {
        if let Some(m) = self.func_instances.get(&(i, args.clone())) {
            return Ok(m.clone());
        }
        if self.func_instances.len() > 2000 {
            return err(pos, "too many generic instances (is a generic function expanding forever?)");
        }
        let ast = self.ast;
        let f = &ast.funcs[i];
        let mut ctx = Ctx::new(f.pos.file);
        ctx.env = f.generics.iter().cloned().zip(args.iter().copied()).collect();
        let mut params = Vec::new();
        for (_, te, ppos) in &f.params {
            let t = self.resolve(te, &ctx)?;
            if t == VOID {
                return err(*ppos, "a parameter cannot have type 'void'");
            }
            params.push(t);
        }
        let ret = self.resolve(&f.ret, &ctx)?;
        let cname = format!("fn{}_{}", self.id(), f.name.replace('.', "_"));
        let m = Method { name: f.name.clone(), params, ret, cname, export: f.export, private: false, owner: 0, has_body: true, is_static: true };
        self.func_instances.insert((i, args), m.clone());
        self.func_queue.push_back((i, m.clone(), ctx.env));
        Ok(m)
    }

    fn alloc_func(&mut self, n: usize) {
        let ty = self.noms[n].ty;
        let is_class = self.noms[n].kind == ast::Kind::Class;
        let me = Expr { ty, kind: E::Lit("self".into()) };
        let mut body = Vec::new();
        if is_class {
            body.push(ir::Stmt::Let(
                "self".into(),
                ty,
                Some(Expr { ty, kind: E::Lit(format!("oo_new_obj(sizeof(struct S{n}), {n})")) }),
            ));
        } else {
            body.push(ir::Stmt::Let("self".into(), ty, Some(Expr { ty, kind: E::Lit(format!("(S{n}){{0}}")) })));
        }
        for f in self.layout(n) {
            let target = if is_class {
                Place::ObjField(me.clone(), n, f.cname)
            } else {
                Place::Field(Box::new(Place::Var("self".into())), f.cname)
            };
            let value = Expr { ty: f.ty, kind: E::Lit(format!("@default{}", f.ty)) };
            body.push(assign_stmt(target, value));
        }
        body.push(ir::Stmt::Return(Some(me)));
        self.out.push(ir::Func { name: format!("new{n}"), params: vec![], ret: ty, body });
    }

    /// Checks every body that belongs to one type.
    fn bodies(&mut self, n: usize) -> Res<()> {
        let ast = self.ast;
        let Some(d) = ast.types.get(self.noms[n].decl) else { return Ok(()) };
        if d.kind == ast::Kind::Enum {
            return Ok(());
        }
        if d.kind == ast::Kind::Class {
            self.check_complete(n)?;
        }
        let self_ty = self.noms[n].ty;
        let methods = self.noms[n].methods.clone();
        for (f, m) in d.methods.iter().zip(methods) {
            if f.body.is_none() {
                continue;
            }
            let ctx = self.member_ctx(n, !m.is_static);
            let me = (!m.is_static).then_some(self_ty);
            self.function(f, &m, ctx, me)?;
        }
        if d.kind == ast::Kind::Interface {
            return Ok(());
        }
        self.alloc_func(n);
        let ctors = self.noms[n].ctors.clone();
        for (i, m) in ctors.iter().enumerate() {
            self.ctor(n, d.ctors.get(i), m)?;
        }
        if let Some(f) = &d.dtor {
            let m = self.ctor_entry(n, Vec::new(), format!("dtor{n}"), true);
            let ctx = self.member_ctx(n, true);
            self.function(f, &m, ctx, Some(self_ty))?;
        }
        Ok(())
    }

    fn params(&mut self, f: &ast::Func, m: &Method, ctx: &mut Ctx) -> Res<Vec<(String, Ty)>> {
        let mut out = Vec::new();
        for ((name, _, pos), &ty) in f.params.iter().zip(&m.params) {
            let cname = self.declare(ctx, name, ty, None, *pos)?;
            out.push((cname, ty));
        }
        Ok(out)
    }

    fn self_param(&self, ty: Ty) -> (String, Ty) {
        // Struct methods get a pointer so that they can change the value.
        let is_struct = matches!(self.t.kind(ty), TK::Nom(n) if self.noms[*n].kind == ast::Kind::Struct);
        (if is_struct { "*self".into() } else { "self".into() }, ty)
    }

    fn function(&mut self, f: &ast::Func, m: &Method, mut ctx: Ctx, me: Option<Ty>) -> Res<()> {
        ctx.ret = m.ret;
        let mut params = Vec::new();
        if let Some(ty) = me {
            params.push(self.self_param(ty));
        }
        params.extend(self.params(f, m, &mut ctx)?);
        let before = self.errors.len();
        let body = self.block(f.body.as_deref().expect("has a body"), &mut ctx)?;
        if m.ret != VOID && !stmt::diverges(&body) && self.errors.len() == before {
            let short = f.name.rsplit('.').next().unwrap_or(&f.name);
            return err(f.pos, format!("'{short}' does not return a value on every path"));
        }
        self.out.push(ir::Func { name: m.cname.clone(), params, ret: m.ret, body });
        Ok(())
    }

    /// Lowers a constructor: chain or parent call, field initializers, body.
    fn ctor(&mut self, n: usize, f: Option<&ast::Func>, m: &Method) -> Res<()> {
        let ast = self.ast;
        let d = &ast.types[self.noms[n].decl];
        let ty = self.noms[n].ty;
        let is_class = d.kind == ast::Kind::Class;
        let mut ctx = self.member_ctx(n, true);
        let mut params = vec![self.self_param(ty)];
        if let Some(f) = f {
            params.extend(self.params(f, m, &mut ctx)?);
        }
        ctx.in_ctor = true;
        let mut stmts: &[ast::Stmt] = f.and_then(|f| f.body.as_deref()).unwrap_or(&[]);
        let pos = f.map_or(d.pos, |f| f.pos);

        let mut chain = None;
        if let Some(ast::Stmt::Expr(e)) = stmts.first() {
            if let ast::ExprKind::Call(k, args) = &e.kind {
                if k == "this" || k == "super" {
                    chain = Some((k.as_str(), args, e.pos));
                    stmts = &stmts[1..];
                }
            }
        }
        let mut body = Vec::new();
        let parent = self.noms[n].parent;
        let delegated = matches!(chain, Some(("this", ..)));
        let (target, args, cpos): (Option<usize>, &[ast::Expr], Pos) = match chain {
            Some(("this", a, p)) => (Some(n), a, p),
            Some((_, a, p)) => {
                if parent.is_none() {
                    return err(p, "there is no parent class for 'super'");
                }
                (parent, a, p)
            }
            None => (parent, &[], pos),
        };
        if let Some(target) = target {
            self.ensure(target)?;
            // Arguments cannot use the object, which is not built yet.
            ctx.has_self = false;
            let candidates = self.noms[target].ctors.clone();
            let (chosen, args) = self.pick(&candidates, args, &mut ctx, cpos, "constructor")?;
            ctx.has_self = true;
            if delegated && chosen.cname == m.cname {
                return err(cpos, "a constructor cannot call itself");
            }
            let mut all = vec![Expr { ty, kind: E::Lit("self".into()) }];
            all.extend(args);
            body.push(ir::Stmt::Expr(call(&chosen.cname, VOID, all)));
        }
        if !delegated {
            for field in d.fields.iter().filter(|x| !x.is_static) {
                let Some(init) = &field.init else { continue };
                let info = self.noms[n].fields.iter().find(|x| x.name == field.name).expect("field").clone();
                let mut fctx = self.member_ctx(n, true);
                let value = self.require(init, info.ty, &mut fctx)?;
                let target = if is_class {
                    Place::ObjField(Expr { ty, kind: E::Lit("self".into()) }, n, info.cname)
                } else {
                    Place::Field(Box::new(Place::Deref("self".into(), ty)), info.cname)
                };
                body.push(assign_stmt(target, value));
            }
        }
        body.extend(self.block(stmts, &mut ctx)?);
        self.out.push(ir::Func { name: m.cname.clone(), params, ret: VOID, body });
        Ok(())
    }
}

pub fn call(name: &str, ret: Ty, args: Vec<Expr>) -> Expr {
    let holes: Vec<String> = (0..args.len()).map(|i| format!("{{{i}}}")).collect();
    Expr { ty: ret, kind: E::Op(format!("{name}({})", holes.join(", ")), args) }
}

pub fn assign_stmt(place: Place, value: Expr) -> ir::Stmt {
    let ty = value.ty;
    ir::Stmt::Expr(Expr { ty, kind: E::Assign { place: Box::new(place), op: None, value: Box::new(value) } })
}

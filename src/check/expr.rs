//! Expressions.

use super::decls::call;
use super::*;
use crate::ast::{BinOp, ExprKind as A, Kind};

/// What a name, member or index turned out to be.
enum Access {
    /// A storage location; the `Option` says why it cannot be written.
    Place(Place, Ty, Option<&'static str>),
    Prop { object: Expr, get: Option<Method>, set: Option<Method>, ty: Ty },
    Value(Expr),
}

fn lit(ty: Ty, s: impl Into<String>) -> Expr {
    Expr { ty, kind: E::Lit(s.into()) }
}

pub fn op(ty: Ty, template: impl Into<String>, args: Vec<Expr>) -> Expr {
    Expr { ty, kind: E::Op(template.into(), args) }
}

fn load(place: Place, ty: Ty) -> Expr {
    Expr { ty, kind: E::Load(Box::new(place)) }
}

pub fn default_of(ty: Ty) -> Expr {
    lit(ty, format!("@default{ty}"))
}

/// Octal escapes are always three digits, so a following digit cannot merge in.
fn c_string(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() {
        match b {
            b' '..=b'~' if !matches!(b, b'"' | b'\\' | b'?' | b'@' | b'{') => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push('"');
    out
}

/// Literal expressions take their type from where they are used.
fn is_flexible(e: &ast::Expr) -> bool {
    match &e.kind {
        A::Int(_) | A::Float(_) => true,
        A::Neg(a) | A::BitNot(a) => is_flexible(a),
        A::Binary(BinOp::Shl | BinOp::Shr, a, _) => is_flexible(a),
        A::Binary(_, a, b) | A::Cond(_, a, b) => is_flexible(a) && is_flexible(b),
        _ => false,
    }
}

fn has_float(e: &ast::Expr) -> bool {
    match &e.kind {
        A::Float(_) => true,
        A::Neg(a) => has_float(a),
        A::Binary(_, a, b) | A::Cond(_, a, b) => has_float(a) || has_float(b),
        _ => false,
    }
}

/// Needs to know the expected type before it can be typed at all.
fn is_contextual(e: &ast::Expr) -> bool {
    match &e.kind {
        A::Null | A::List(_) | A::Map(_) => true,
        A::Call(n, _) => n == "ok" || n == "err",
        _ => false,
    }
}

/// Six decimal places, stored as a whole number of millionths.
fn decimal_text(s: &str, negative: bool, pos: Pos) -> Res<String> {
    let bad = || err(pos, "a 'decimal' literal has at most 6 decimal places and must fit in range");
    if s.contains('e') {
        return bad();
    }
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if frac.trim_end_matches('0').len() > 6 {
        return bad();
    }
    let frac = format!("{:0<6}", &frac[..frac.len().min(6)]);
    let parsed = format!("{}{whole}{frac}", if negative { "-" } else { "" }).parse::<i64>();
    match parsed {
        Ok(i64::MIN) => Ok("INT64_MIN".into()),
        Ok(v) => Ok(format!("INT64_C({v})")),
        Err(_) => bad(),
    }
}

impl<'a> Checker<'a> {
    pub fn tag(&self, t: Ty) -> String {
        match self.t.kind(t) {
            TK::Int { bits, signed, .. } => format!("{}{bits}", if *signed { "i" } else { "u" }),
            TK::Float => "f32".into(),
            TK::Double => "f64".into(),
            TK::Decimal => "dec".into(),
            TK::Char => "char".into(),
            TK::Bool => "bool".into(),
            _ => "str".into(),
        }
    }

    fn nom_of(&self, t: Ty) -> Option<usize> {
        match self.t.kind(t) {
            TK::Nom(n) => Some(*n),
            _ => None,
        }
    }

    fn kind_of(&self, t: Ty) -> Option<Kind> {
        self.nom_of(t).map(|n| self.noms[n].kind)
    }

    fn is_ref(&self, t: Ty) -> bool {
        matches!(self.kind_of(t), Some(Kind::Class | Kind::Interface))
            || matches!(self.t.kind(t), TK::Array(..) | TK::Dict(..) | TK::Fn(..) | TK::Pointer)
            || self.is_tagged(t)
    }

    fn int_literal(&self, value: i128, ty: Ty, pos: Pos) -> Res<Expr> {
        match self.t.int_range(ty) {
            Some((lo, hi)) if value >= lo && value <= hi => {
                let text = if value == i64::MIN as i128 {
                    "INT64_MIN".into()
                } else if value > i64::MAX as i128 {
                    format!("UINT64_C({value})")
                } else {
                    format!("INT64_C({value})")
                };
                Ok(lit(ty, format!("((@T{ty};){text})")))
            }
            _ => err(pos, format!("{value} does not fit in '{}'", self.show(ty))),
        }
    }

    pub fn declare(&mut self, ctx: &mut Ctx, name: &str, ty: Ty, readonly: Option<&'static str>, pos: Pos) -> Res<String> {
        if ty == VOID {
            return err(pos, "a variable cannot have type 'void'");
        }
        if RESERVED.contains(&name) || PRIMITIVES.iter().any(|p| p.0 == name) {
            return err(pos, format!("'{name}' is a reserved name"));
        }
        let cname = format!("v{}_{name}", self.id());
        let local = Local { cname: cname.clone(), ty, readonly };
        if ctx.scopes.last_mut().expect("scope").insert(name.to_string(), local).is_some() {
            return err(pos, format!("'{name}' is already declared in this scope"));
        }
        Ok(cname)
    }

    /// Extra steps needed to use a `from` where a `to` is wanted.
    fn cost(&self, from: Ty, to: Ty) -> Option<u32> {
        if from == to {
            return Some(0);
        }
        match (self.t.kind(from), self.t.kind(to)) {
            (TK::Nom(a), TK::Nom(b)) if self.noms[*a].kind != Kind::Struct => self.is_sub(*a, *b),
            (TK::Array(a, Some(_)), TK::Array(b, None)) if a == b => Some(1),
            (_, TK::Opt(inner)) => self.cost(from, *inner).map(|c| c + 1),
            _ => None,
        }
    }

    fn coerce(&mut self, mut x: Expr, to: Ty, pos: Pos) -> Res<Expr> {
        if x.ty == to {
            return Ok(x);
        }
        if self.cost(x.ty, to).is_none() {
            return err(pos, format!("expected '{}', found '{}' (conversions must be explicit)", self.show(to), self.show(x.ty)));
        }
        if let TK::Opt(inner) = *self.t.kind(to) {
            let x = self.coerce(x, inner, pos)?;
            return Ok(op(to, format!("((T{to}){{.has = 1, .v = {{0}}}})"), vec![x]));
        }
        x.ty = to;
        Ok(x)
    }

    pub fn require(&mut self, e: &ast::Expr, ty: Ty, ctx: &mut Ctx) -> Res<Expr> {
        let x = self.check(e, Some(ty), ctx)?;
        self.coerce(x, ty, e.pos)
    }

    /// Types two operands that must match, letting a literal follow the other side.
    fn pair(&mut self, a: &ast::Expr, b: &ast::Expr, want: Option<Ty>, ctx: &mut Ctx) -> Res<(Expr, Expr)> {
        let b_first = is_flexible(a) && (!is_flexible(b) || (has_float(b) && !has_float(a))) || matches!(a.kind, A::Null);
        if b_first {
            let y = self.check(b, want, ctx)?;
            Ok((self.require(a, y.ty, ctx)?, y))
        } else {
            let x = self.check(a, want, ctx)?;
            let y = self.require(b, x.ty, ctx)?;
            Ok((x, y))
        }
    }

    /// Members are private to their file, or to their type if marked `private`.
    fn accessible(&self, export: bool, private: bool, owner: usize, ctx: &Ctx) -> bool {
        if ctx.class.map_or(false, |c| self.noms[c].decl == self.noms[owner].decl) {
            return true;
        }
        !private && (export || self.file_of(owner) == ctx.file)
    }

    fn hidden(&self, name: &str, private: bool, owner: usize) -> String {
        if private {
            format!("'{name}' is private to '{}'", self.noms[owner].name)
        } else {
            format!("'{name}' is private to its file (mark it 'export')")
        }
    }

    fn self_expr(&self, ctx: &Ctx, pos: Pos) -> Res<Expr> {
        match ctx.class {
            Some(c) if ctx.has_self => {
                let ty = self.noms[c].ty;
                Ok(match self.noms[c].kind {
                    Kind::Struct => load(Place::Deref("self".into(), ty), ty),
                    _ => lit(ty, "self"),
                })
            }
            _ => err(pos, "there is no 'self' here"),
        }
    }

    /// `ns.name`, when `ns` is a namespace and not a value.
    fn namespaced(&self, base: &ast::Expr, name: &str, ctx: &Ctx) -> Option<String> {
        let A::Name(ns) = &base.kind else { return None };
        let hidden = self.local(ctx, ns).is_some() || self.globals.contains_key(ns) || self.decl_names.contains_key(ns);
        let renamed = self.ast.renames[ctx.file as usize].contains_key(ns);
        (!hidden && (renamed || self.is_namespace(ns))).then(|| self.unalias(&format!("{ns}.{name}"), ctx.file))
    }

    fn local<'c>(&self, ctx: &'c Ctx, name: &str) -> Option<&'c Local> {
        ctx.scopes.iter().rev().find_map(|s| s.get(name)).or_else(|| ctx.outer.get(name))
    }

    /// A type name used to reach static members, unless a value hides it.
    fn static_type(&mut self, e: &ast::Expr, ctx: &Ctx) -> Res<Option<usize>> {
        let written = match &e.kind {
            A::Name(name) => name.clone(),
            A::Field(base, name) => match self.namespaced(base, name, ctx) {
                Some(full) => full,
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        if self.local(ctx, &written).is_some() || self.globals.contains_key(&written) {
            return Ok(None);
        }
        let name = self.qualify(&self.decl_names, &written, ctx.file);
        let Some(&d) = self.decl_names.get(&name) else { return Ok(None) };
        let ast = self.ast;
        let decl = &ast.types[d];
        self.visible(decl.pos.file, decl.export, ctx.file, &name, e.pos)?;
        if !decl.generics.is_empty() {
            return err(e.pos, "generic types have no static members");
        }
        let n = self.instance(d, Vec::new(), e.pos)?;
        self.ensure(n)?;
        Ok(Some(n))
    }

    /// Field or property `name` of the object or struct `base`.
    fn member(&mut self, base: Access, name: &str, ctx: &Ctx, pos: Pos) -> Res<Access> {
        let ty = self.access_ty(&base);
        if name == "length" {
            let n = match self.t.kind(ty) {
                TK::Str => Some("oo_strlen({0})".to_string()),
                TK::Array(..) => Some(format!("oo_len({{0}}, {})", pos.at())),
                TK::Dict(..) => Some(format!("oo_dict_len({{0}}, {})", pos.at())),
                _ => None,
            };
            if let Some(template) = n {
                let v = self.value(base, pos)?;
                return Ok(Access::Value(op(INT, template, vec![v])));
            }
        }
        let Some(n) = self.nom_of(ty) else {
            return err(pos, format!("'{}' has no member '{name}'", self.show(ty)));
        };
        self.ensure(n)?;
        let found = self.layout(n).into_iter().rev().find(|f| f.name == name);
        if let Some(f) = found {
            if !self.accessible(f.export, f.private, f.owner, ctx) {
                return err(pos, self.hidden(name, f.private, f.owner));
            }
            let frozen = f.is_const.then_some("constant field");
            if self.noms[n].kind == Kind::Struct {
                return Ok(match base {
                    Access::Place(p, _, why) => Access::Place(Place::Field(Box::new(p), f.cname), f.ty, why.or(frozen)),
                    other => {
                        let v = self.value(other, pos)?;
                        Access::Place(Place::Field(Box::new(Place::Temp(v)), f.cname), f.ty, Some("temporary copy"))
                    }
                });
            }
            let object = self.value(base, pos)?;
            let object = op(ty, format!("oo_nn({{0}}, {})", pos.at()), vec![object]);
            return Ok(Access::Place(Place::ObjField(object, n, f.cname), f.ty, frozen));
        }
        let get = self.methods(n, &format!("get.{name}")).into_iter().next();
        let set = self.methods(n, &format!("set.{name}")).into_iter().next();
        let Some(any) = get.as_ref().or(set.as_ref()) else {
            return err(pos, format!("'{}' has no member '{name}'", self.noms[n].name));
        };
        if !self.accessible(any.export, any.private, any.owner, ctx) {
            return err(pos, self.hidden(name, any.private, any.owner));
        }
        let pty = get.as_ref().map_or_else(|| set.as_ref().expect("one exists").params[0], |g| g.ret);
        let object = if self.noms[n].kind == Kind::Struct {
            let place = self.to_place(base, pos)?;
            Expr { ty, kind: E::Addr(Box::new(place)) }
        } else {
            let v = self.value(base, pos)?;
            op(ty, format!("oo_nn({{0}}, {})", pos.at()), vec![v])
        };
        Ok(Access::Prop { object, get, set, ty: pty })
    }

    fn access_ty(&self, a: &Access) -> Ty {
        match a {
            Access::Place(_, t, _) | Access::Prop { ty: t, .. } => *t,
            Access::Value(v) => v.ty,
        }
    }

    /// The function that runs when method `m` is called on an object or struct.
    fn target(&mut self, m: &Method, owner_is_struct: bool) -> String {
        if !m.private && !owner_is_struct && !m.is_static {
            self.dispatcher(m)
        } else {
            m.cname.clone()
        }
    }

    fn value(&mut self, a: Access, pos: Pos) -> Res<Expr> {
        match a {
            Access::Value(v) => Ok(v),
            Access::Place(p, t, _) => Ok(load(p, t)),
            Access::Prop { object, get, ty, .. } => {
                let Some(get) = get else { return err(pos, "this property has no 'get'") };
                let is_struct = matches!(object.kind, E::Addr(_));
                let f = self.target(&get, is_struct);
                Ok(call(&f, ty, vec![object]))
            }
        }
    }

    fn to_place(&mut self, a: Access, pos: Pos) -> Res<Place> {
        match a {
            // A constant struct is copied so that methods cannot change it.
            Access::Place(p, _, None) => Ok(p),
            other => Ok(Place::Temp(self.value(other, pos)?)),
        }
    }

    fn access(&mut self, e: &ast::Expr, ctx: &mut Ctx) -> Res<Access> {
        let pos = e.pos;
        match &e.kind {
            A::Name(name) => {
                if let Some(l) = ctx.scopes.iter().rev().find_map(|s| s.get(name)) {
                    return Ok(Access::Place(Place::Var(l.cname.clone()), l.ty, l.readonly));
                }
                if let Some(l) = ctx.outer.get(name).cloned() {
                    // A lambda takes a copy of each outer local it mentions.
                    let cname = format!("v{}_{name}", self.id());
                    let local = Local { cname: cname.clone(), ty: l.ty, readonly: Some("captured variable") };
                    ctx.scopes[0].insert(name.clone(), local);
                    ctx.captures.push((name.clone(), cname.clone(), l.ty));
                    return Ok(Access::Place(Place::Var(cname), l.ty, Some("captured variable")));
                }
                if let Some(c) = ctx.class {
                    let mut cur = Some(c);
                    while let Some(k) = cur {
                        if let Some(f) = self.noms[k].statics.iter().find(|f| &f.name == name) {
                            if self.accessible(f.export, f.private, f.owner, ctx) {
                                return Ok(Access::Place(Place::Var(f.cname.clone()), f.ty, f.is_const.then_some("constant")));
                            }
                        }
                        cur = self.noms[k].parent;
                    }
                    let is_member = self.layout(c).iter().any(|f| &f.name == name)
                        || !self.methods(c, &format!("get.{name}")).is_empty()
                        || !self.methods(c, &format!("set.{name}")).is_empty();
                    if is_member {
                        let me = self.self_expr(ctx, pos)?;
                        let base = match self.noms[c].kind {
                            Kind::Struct => Access::Place(Place::Deref("self".into(), me.ty), me.ty, None),
                            _ => Access::Value(me),
                        };
                        return self.member(base, name, ctx, pos);
                    }
                }
                let full = self.qualify(&self.globals, name, ctx.file);
                let Some(g) = self.globals.get(&full).cloned() else {
                    if let Some(why) = self.ast.c_problems.get(name) {
                        return err(pos, format!("'{name}' {why}"));
                    }
                    return err(pos, format!("unknown name '{name}'"));
                };
                self.visible(g.file, g.export, ctx.file, name, pos)?;
                Ok(Access::Place(Place::Var(g.cname), g.ty, g.is_const.then_some("constant")))
            }
            A::SelfRef => {
                let me = self.self_expr(ctx, pos)?;
                Ok(match me.kind {
                    E::Load(p) => Access::Place(*p, me.ty, None),
                    _ => Access::Value(me),
                })
            }
            A::Field(base, name) => {
                if let Some(full) = self.namespaced(base, name, ctx) {
                    return self.access(&ast::Expr { kind: A::Name(full), pos }, ctx);
                }
                if let Some(n) = self.static_type(base, ctx)? {
                    if self.noms[n].kind == Kind::Enum {
                        let Some(v) = self.noms[n].values.iter().find(|v| &v.0 == name).map(|v| v.1) else {
                            return err(pos, format!("'{}' has no value '{name}'", self.noms[n].name));
                        };
                        if !self.noms[n].payloads.is_empty() {
                            return Ok(Access::Value(self.variant(n, name, &[], ctx, pos)?));
                        }
                        return Ok(Access::Value(lit(self.noms[n].ty, format!("({v})"))));
                    }
                    let Some(f) = self.noms[n].statics.iter().find(|f| &f.name == name).cloned() else {
                        return err(pos, format!("'{}' has no static member '{name}'", self.noms[n].name));
                    };
                    if !self.accessible(f.export, f.private, f.owner, ctx) {
                        return err(pos, format!("'{name}' is private"));
                    }
                    return Ok(Access::Place(Place::Var(f.cname), f.ty, f.is_const.then_some("constant")));
                }
                let base = self.access(base, ctx)?;
                self.member(base, name, ctx, pos)
            }
            A::Index(base, index) => {
                let base = self.check(base, None, ctx)?;
                match *self.t.kind(base.ty) {
                    TK::Array(elem, _) => {
                        let i = self.integer(index, ctx)?;
                        Ok(Access::Place(Place::Index(base, i, pos.at()), elem, None))
                    }
                    TK::Dict(k, v) => {
                        let key = self.require(index, k, ctx)?;
                        Ok(Access::Place(Place::Entry { dict: base, key, insert: false, line: pos.at() }, v, None))
                    }
                    _ if base.ty == STR => {
                        let i = self.integer(index, ctx)?;
                        Ok(Access::Value(op(CHAR, format!("oo_char_at({{0}}, (int64_t){{1}}, {})", pos.at()), vec![base, i])))
                    }
                    _ => err(pos, format!("'{}' cannot be indexed", self.show(base.ty))),
                }
            }
            _ => {
                let v = self.check(e, None, ctx)?;
                Ok(Access::Value(v))
            }
        }
    }

    fn integer(&mut self, e: &ast::Expr, ctx: &mut Ctx) -> Res<Expr> {
        let x = self.check(e, None, ctx)?;
        if !self.t.is_int(x.ty) {
            return err(e.pos, format!("an index must be an integer, found '{}'", self.show(x.ty)));
        }
        Ok(x)
    }

    fn arithmetic(&mut self, o: BinOp, a: Expr, b: Expr, pos: Pos) -> Res<Expr> {
        let t = a.ty;
        if t == STR && o == BinOp::Add {
            return Ok(op(STR, "oo_concat({0}, {1})", vec![a, b]));
        }
        if o.is_bits() && !self.t.is_int(t) {
            return err(pos, format!("'{}' needs integers, found '{}'", o.symbol(), self.show(t)));
        }
        if !self.t.is_numeric(t) || (t == DECIMAL && o == BinOp::Pow) {
            return err(pos, format!("'{}' does not work on '{}'", o.symbol(), self.show(t)));
        }
        let template = self.arithmetic_template(o, t, pos);
        Ok(op(t, template, vec![a, b]))
    }

    /// The text for one `{value:spec}`. A spec is `[-][0][width][.places]`, `x` or `b`.
    fn formatted(&mut self, x: Expr, spec: &str, pos: Pos) -> Res<Expr> {
        let ty = x.ty;
        let at = pos.at();
        let bad = || err(pos, format!("'{spec}' is not a format for '{}'", self.show(ty)));
        let mut rest = spec;
        let mut radix = 10;
        if let Some(r) = rest.strip_suffix('x').or_else(|| rest.strip_suffix('X')) {
            (rest, radix) = (r, 16);
        } else if let Some(r) = rest.strip_suffix('b') {
            (rest, radix) = (r, 2);
        }
        let (width, places) = match rest.split_once('.') {
            Some((w, p)) => (w, Some(p)),
            None => (rest, None),
        };
        let left = width.starts_with('-');
        let width = width.strip_prefix('-').unwrap_or(width);
        let zero = width.len() > 1 && width.starts_with('0') || width == "0";
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !width.is_empty() && !digits(width) || places.map_or(false, |p| !digits(p)) {
            return bad();
        }
        let width: u32 = width.parse().unwrap_or(0);
        let places: Option<u32> = places.and_then(|p| p.parse().ok());
        if width > 1000 || places.map_or(false, |p| p > 17) || zero && (left || !self.t.is_numeric(ty)) {
            return bad();
        }
        let is_uint = matches!(self.t.kind(ty), TK::Int { signed: false, .. });
        let text = if radix != 10 {
            if !self.t.is_int(ty) || places.is_some() {
                return bad();
            }
            // Negative numbers show their bits at their own size.
            let bits = match self.t.kind(ty) {
                TK::Int { bits, .. } => *bits,
                _ => 64,
            };
            let mask = if bits == 64 { "UINT64_MAX".to_string() } else { format!("((UINT64_C(1) << {bits}) - 1)") };
            let upper = spec.ends_with('X');
            op(STR, format!("oo_str_radix((uint64_t){{0}} & {mask}, {radix}, {upper})"), vec![x])
        } else if let Some(p) = places {
            match ty {
                FLOAT | DOUBLE => op(STR, format!("oo_str_places({{0}}, {p})"), vec![x]),
                DECIMAL => op(STR, format!("oo_str_dec_places({{0}}, {p}, {at})"), vec![x]),
                _ => return bad(),
            }
        } else {
            let code = match self.t.kind(ty) {
                TK::Nom(n) if !self.noms[*n].payloads.is_empty() => format!("oo_enum{n}(((oo_obj *)oo_nn({{0}}, {at}))->id)"),
                TK::Nom(n) if self.noms[*n].kind == Kind::Enum => format!("oo_enum{n}({{0}})"),
                TK::Int { .. } if is_uint => "oo_str_u64({0})".into(),
                TK::Int { .. } => "oo_str_i64({0})".into(),
                TK::Str => "{0}".into(),
                TK::Bool | TK::Char | TK::Float | TK::Double | TK::Decimal => format!("oo_str_{}({{0}})", self.tag(ty)),
                _ => return err(pos, format!("cannot turn '{}' into text", self.show(ty))),
            };
            op(STR, code, vec![x])
        };
        if width == 0 {
            return Ok(text);
        }
        Ok(op(STR, format!("oo_pad({{0}}, {width}, {left}, {zero})"), vec![text]))
    }

    fn arithmetic_template(&self, o: BinOp, t: Ty, pos: Pos) -> String {
        if matches!(o, BinOp::Shl | BinOp::Shr) {
            return format!("oo_{}_{}({{0}}, (int64_t){{1}}, {})", o.name(), self.tag(t), pos.at());
        }
        if o.is_bits() {
            let c = match o {
                BinOp::BitAnd => "&",
                BinOp::BitOr => "|",
                _ => "^",
            };
            return format!("((@T{t};)({{0}} {c} {{1}}))");
        }
        if self.t.is_int(t) || t == DECIMAL {
            return format!("oo_{}_{}({{0}}, {{1}}, {})", o.name(), self.tag(t), pos.at());
        }
        let f = if t == FLOAT { "f" } else { "" };
        match o {
            BinOp::Rem => format!("__builtin_fmod{f}({{0}}, {{1}})"),
            BinOp::Pow => format!("__builtin_pow{f}({{0}}, {{1}})"),
            _ => format!("({{0}} {} {{1}})", o.symbol()),
        }
    }

    pub fn check(&mut self, e: &ast::Expr, want: Option<Ty>, ctx: &mut Ctx) -> Res<Expr> {
        let pos = e.pos;
        // Inside `T?`, literals and collections aim for `T`.
        let inner = want.map(|w| match self.t.kind(w) {
            TK::Opt(i) => *i,
            _ => w,
        });
        match &e.kind {
            A::Int(v) => {
                let ty = inner.filter(|&t| self.t.is_int(t)).unwrap_or(INT);
                self.int_literal(*v as i128, ty, pos)
            }
            A::Float(s) => {
                let ty = inner.filter(|&t| self.t.is_real(t) || t == DECIMAL).unwrap_or(DOUBLE);
                if ty == DECIMAL {
                    return Ok(lit(ty, decimal_text(s, false, pos)?));
                }
                let v: f64 = s.parse().expect("lexer checked");
                if ty == FLOAT {
                    if !(v as f32).is_finite() {
                        return err(pos, "value does not fit in 'float'");
                    }
                    Ok(lit(ty, format!("((float){:?})", v as f32 as f64)))
                } else {
                    Ok(lit(ty, format!("{v:?}")))
                }
            }
            A::Str(s) => Ok(lit(STR, c_string(s))),
            A::Char(c) => Ok(lit(CHAR, format!("((uint32_t){})", *c as u32))),
            A::Bool(b) => Ok(lit(BOOL, b.to_string())),
            A::Null => match want {
                Some(w) if self.is_ref(w) => Ok(lit(w, "0")),
                Some(w) if matches!(self.t.kind(w), TK::Opt(_)) => Ok(default_of(w)),
                Some(w) => err(pos, format!("'{}' cannot be null", self.show(w))),
                None => err(pos, "cannot tell what type this 'null' is"),
            },
            A::Name(name) if self.names_function(name, ctx) => self.function_value(name, inner, ctx, pos),
            A::Is(value, te) | A::As(value, te) => self.type_test(value, te, matches!(e.kind, A::Is(..)), ctx, pos),
            A::Lambda(params, ret, body) => self.lambda(params, ret, body, ctx, pos),
            A::Apply(callee, args) => {
                let f = self.check(callee, None, ctx)?;
                self.apply(f, args, ctx, pos)
            }
            A::Name(_) | A::SelfRef | A::Field(..) | A::Index(..) => {
                let a = self.access(e, ctx)?;
                self.value(a, pos)
            }
            A::Slice(base, lo, hi) => {
                let base = self.check(base, None, ctx)?;
                if base.ty == STR {
                    let lo = self.integer(lo, ctx)?;
                    let hi = self.integer(hi, ctx)?;
                    let t = format!("oo_substring({{0}}, (int64_t){{1}}, (int64_t){{2}}, {})", pos.at());
                    return Ok(op(STR, t, vec![base, lo, hi]));
                }
                let TK::Array(elem, _) = *self.t.kind(base.ty) else {
                    return err(pos, "only arrays and strings can be sliced");
                };
                let lo = self.integer(lo, ctx)?;
                let hi = self.integer(hi, ctx)?;
                let ty = self.t.intern(TK::Array(elem, None));
                Ok(op(ty, format!("oo_array_slice({{0}}, {{1}}, {{2}}, {})", pos.at()), vec![base, lo, hi]))
            }
            A::List(items) => {
                let expected = inner.and_then(|t| match *self.t.kind(t) {
                    TK::Array(el, n) => Some((t, Some(el), n)),
                    TK::Dict(..) if items.is_empty() => Some((t, None, None)),
                    _ => None,
                });
                if let Some((t, None, _)) = expected {
                    return Ok(Expr { ty: t, kind: E::Map(Vec::new()) });
                }
                let (ty, elem, mut out) = match expected {
                    Some((t, el, size)) => {
                        if size.map_or(false, |n| n != items.len() as u64) {
                            return err(pos, format!("expected {} values", size.unwrap_or(0)));
                        }
                        (Some(t), el.expect("array"), Vec::new())
                    }
                    None => {
                        let Some(lead) = items.iter().position(|i| !is_flexible(i)).or_else(|| items.iter().position(has_float)).or((!items.is_empty()).then_some(0)) else {
                            return err(pos, "cannot tell what type this empty list is");
                        };
                        let el = self.check(&items[lead], None, ctx)?.ty;
                        (None, el, Vec::new())
                    }
                };
                for i in items {
                    out.push(self.require(i, elem, ctx)?);
                }
                if elem == VOID {
                    return err(pos, "an array cannot hold 'void'");
                }
                let ty = ty.unwrap_or_else(|| self.t.intern(TK::Array(elem, None)));
                Ok(Expr { ty, kind: E::List(out) })
            }
            A::Map(pairs) => {
                let (kt, vt) = match inner.map(|t| self.t.kind(t).clone()) {
                    Some(TK::Dict(k, v)) => (k, v),
                    _ => {
                        let Some((k, v)) = pairs.first() else {
                            return err(pos, "cannot tell what type this empty dictionary is");
                        };
                        let k = self.check(k, None, ctx)?.ty;
                        let v = self.check(v, None, ctx)?.ty;
                        if !(self.t.is_int(k) || matches!(k, STR | CHAR | BOOL)) || v == VOID {
                            return err(pos, "invalid dictionary key or value type");
                        }
                        (k, v)
                    }
                };
                let mut out = Vec::new();
                for (k, v) in pairs {
                    out.push((self.require(k, kt, ctx)?, self.require(v, vt, ctx)?));
                }
                let ty = self.t.intern(TK::Dict(kt, vt));
                Ok(Expr { ty, kind: E::Map(out) })
            }
            A::New(te, args) => {
                let t = self.resolve(te, ctx)?;
                let Some(n) = self.nom_of(t).filter(|&n| matches!(self.noms[n].kind, Kind::Class | Kind::Struct)) else {
                    return err(pos, "'new' works with classes and structs");
                };
                self.ensure(n)?;
                let candidates = self.noms[n].ctors.clone();
                let (m, args) = self.pick(&candidates, args, ctx, pos, "constructor")?;
                let file = self.ast.types.get(self.noms[n].decl).map(|d| d.pos.file);
                if !m.export && file.map_or(false, |f| f != ctx.file) {
                    return err(pos, "this constructor is private to its file (mark it 'export')");
                }
                if m.private && !self.accessible(m.export, true, m.owner, ctx) {
                    return err(pos, "this constructor is private");
                }
                let by_value = self.noms[n].kind == Kind::Struct;
                Ok(Expr { ty: t, kind: E::New { alloc: format!("new{n}"), ctor: m.cname, by_value, args } })
            }
            A::Neg(a) => {
                if let A::Int(v) = a.kind {
                    let ty = inner.filter(|&t| self.t.is_int(t)).unwrap_or(INT);
                    return self.int_literal(-(v as i128), ty, pos);
                }
                if let (A::Float(s), Some(DECIMAL)) = (&a.kind, inner) {
                    return Ok(lit(DECIMAL, decimal_text(s, true, pos)?));
                }
                let x = self.check(a, want, ctx)?;
                let t = x.ty;
                if matches!(self.t.kind(t), TK::Int { signed: true, .. }) || t == DECIMAL {
                    Ok(op(t, format!("oo_sub_{}(0, {{0}}, {})", self.tag(t), pos.at()), vec![x]))
                } else if self.t.is_real(t) {
                    Ok(op(t, "(-{0})", vec![x]))
                } else {
                    err(pos, format!("cannot negate '{}'", self.show(t)))
                }
            }
            A::Not(a) => {
                let x = self.require(a, BOOL, ctx)?;
                Ok(op(BOOL, "(!{0})", vec![x]))
            }
            A::And(a, b) | A::Or(a, b) => {
                let x = Box::new(self.require(a, BOOL, ctx)?);
                let y = Box::new(self.require(b, BOOL, ctx)?);
                let kind = if matches!(e.kind, A::And(..)) { E::And(x, y) } else { E::Or(x, y) };
                Ok(Expr { ty: BOOL, kind })
            }
            A::Binary(o @ (BinOp::Shl | BinOp::Shr), a, b) => {
                // The count may be any integer type; the result has the left side's type.
                let x = self.check(a, inner, ctx)?;
                let n = self.check(b, None, ctx)?;
                if !self.t.is_int(x.ty) || !self.t.is_int(n.ty) {
                    return err(pos, format!("'{}' needs integers", o.symbol()));
                }
                let template = format!("oo_{}_{}({{0}}, (int64_t){{1}}, {})", o.name(), self.tag(x.ty), pos.at());
                Ok(op(x.ty, template, vec![x, n]))
            }
            A::BitNot(a) => {
                let x = self.check(a, inner, ctx)?;
                if !self.t.is_int(x.ty) {
                    return err(pos, format!("'~' needs an integer, found '{}'", self.show(x.ty)));
                }
                Ok(op(x.ty, format!("((@T{};)~{{0}})", x.ty), vec![x]))
            }
            A::Range(..) => err(pos, "a range can only be used in a 'case'"),
            A::Interp(parts) => {
                let mut pieces = Vec::new();
                for (value, spec) in parts {
                    match value {
                        None => pieces.push(lit(STR, c_string(spec))),
                        Some(v) => {
                            let x = self.check(v, None, ctx)?;
                            pieces.push(self.formatted(x, spec, v.pos)?);
                        }
                    }
                }
                if pieces.len() < 2 {
                    return Ok(pieces.pop().unwrap_or_else(|| lit(STR, "\"\"")));
                }
                let slots: Vec<String> = (0..pieces.len()).map(|i| format!("{{{i}}}")).collect();
                let code = format!("({{ const char *oo_p[] = {{ {} }}; oo_concat_all(oo_p, {}); }})", slots.join(", "), pieces.len());
                Ok(op(STR, code, pieces))
            }
            A::Binary(o, a, b) => {
                let (x, y) = self.pair(a, b, inner, ctx)?;
                self.arithmetic(*o, x, y, pos)
            }
            A::Compare(operands, ops) => self.compare(operands, ops, ctx, pos),
            A::Assign(target, o, value) => self.assign(target, *o, value, ctx, pos),
            A::Cond(c, a, b) => {
                let c = self.require(c, BOOL, ctx)?;
                let (x, y) = match want {
                    Some(w) => (self.require(a, w, ctx)?, self.require(b, w, ctx)?),
                    None => self.pair(a, b, None, ctx)?,
                };
                if x.ty == VOID {
                    return err(pos, "a conditional expression needs values");
                }
                Ok(Expr { ty: x.ty, kind: E::Cond(c.into(), x.into(), y.into()) })
            }
            A::Call(name, args) => self.call_name(name, args, want, ctx, pos),
            A::GenericCall(name, types, args) => {
                let name = &self.qualify(&self.templates, &self.unalias(name, ctx.file), ctx.file);
                let Some(&i) = self.templates.get(name) else {
                    return err(pos, format!("'{name}' is not a generic function"));
                };
                let ast = self.ast;
                let f = &ast.funcs[i];
                self.visible(f.pos.file, f.export, ctx.file, name, pos)?;
                if types.len() != f.generics.len() {
                    return err(pos, format!("'{name}' takes {} type argument(s)", f.generics.len()));
                }
                let mut resolved = Vec::new();
                for t in types {
                    resolved.push(self.resolve(t, ctx)?);
                }
                if resolved.contains(&VOID) {
                    return err(pos, "'void' cannot be a type argument");
                }
                let m = self.func_instance(i, resolved, pos)?;
                let (m, args) = self.pick(&[m], args, ctx, pos, name)?;
                Ok(call(&m.cname, m.ret, args))
            }
            A::Method(base, name, args) => self.method(base, name, args, ctx, pos),
            A::SuperMethod(name, args) => {
                let me = self.self_expr(ctx, pos)?;
                let Some(p) = ctx.class.and_then(|c| self.noms[c].parent) else {
                    return err(pos, "there is no parent class for 'super'");
                };
                let found: Vec<Method> = self.methods(p, name).into_iter().filter(|m| !m.private && m.has_body && self.accessible(m.export, m.private, m.owner, ctx)).collect();
                let (m, mut args) = self.pick(&found, args, ctx, pos, name)?;
                args.insert(0, me);
                Ok(call(&m.cname, m.ret, args))
            }
        }
    }

    fn compare(&mut self, operands: &[ast::Expr], ops: &[&'static str], ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        let equality = |o: &str| o == "==" || o == "<>";
        // `x == null`
        if let Some(i) = operands.iter().position(|o| matches!(o.kind, A::Null)) {
            if ops.len() != 1 || !equality(ops[0]) {
                return err(pos, "'null' can only be tested with '==' or '<>'");
            }
            let x = self.check(&operands[1 - i], None, ctx)?;
            let empty = if self.is_ref(x.ty) {
                "({0} == 0)"
            } else if matches!(self.t.kind(x.ty), TK::Opt(_)) {
                "(!{0}.has)"
            } else {
                return err(pos, format!("'{}' can never be null", self.show(x.ty)));
            };
            let template = if ops[0] == "==" { empty.to_string() } else { format!("(!{empty})") };
            return Ok(op(BOOL, template, vec![x]));
        }
        let lead = operands
            .iter()
            .position(|o| !is_flexible(o))
            .or_else(|| operands.iter().position(has_float))
            .unwrap_or(0);
        let first = self.check(&operands[lead], None, ctx)?;
        let t = first.ty;
        let mut lowered = Vec::new();
        for (i, o) in operands.iter().enumerate() {
            if i == lead {
                lowered.push(first.clone());
                continue;
            }
            let x = self.check(o, Some(t), ctx)?;
            let related = self.is_ref(t) && (self.cost(x.ty, t).is_some() || self.cost(t, x.ty).is_some());
            lowered.push(if related { x } else { self.coerce(x, t, o.pos)? });
        }
        let is_enum = self.kind_of(t) == Some(Kind::Enum);
        let ordered = self.t.is_numeric(t) || t == CHAR;
        if self.is_tagged(t) {
            return err(pos, "compare an enum that carries data with 'match'");
        }
        let comparable = ordered || matches!(t, BOOL | STR) || is_enum || self.is_ref(t);
        let mut steps = Vec::new();
        for o in ops {
            if !comparable || (!equality(o) && !ordered) {
                return err(pos, format!("'{o}' cannot compare '{}' values", self.show(t)));
            }
            let c = if *o == "<>" { "!=" } else { o };
            steps.push(if t == STR { format!("(oo_strcmp({{0}}, {{1}}) {c} 0)") } else { format!("({{0}} {c} {{1}})") });
        }
        Ok(Expr { ty: BOOL, kind: E::Chain(lowered, steps) })
    }

    fn assign(&mut self, target: &ast::Expr, o: Option<BinOp>, value: &ast::Expr, ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        let a = self.access(target, ctx)?;
        let ty = self.access_ty(&a);
        let joining = ty == STR && o == Some(BinOp::Add);
        if o.is_some() && !self.t.is_numeric(ty) && !joining {
            return err(pos, format!("this operator needs a number, found '{}'", self.show(ty)));
        }
        if o.map_or(false, |o| o.is_bits()) && !self.t.is_int(ty) {
            return err(pos, "bit operators need integers");
        }
        let shifting = matches!(o, Some(BinOp::Shl | BinOp::Shr));
        let template = o.map(|o| {
            if joining {
                "oo_concat({0}, {1})".to_string()
            } else {
                self.arithmetic_template(o, ty, pos)
            }
        });
        let value = Box::new(if shifting {
            self.integer(value, ctx)?
        } else {
            self.require(value, ty, ctx)?
        });
        match a {
            Access::Place(mut place, _, why) => {
                // A constant field may be set by its own constructor.
                let own = match &target.kind {
                    A::Name(_) => true,
                    A::Field(base, _) => matches!(base.kind, A::SelfRef),
                    _ => false,
                };
                let in_ctor = why == Some("constant field") && ctx.in_ctor && own;
                if let Some(why) = why.filter(|_| !in_ctor) {
                    return err(pos, format!("cannot assign to a {why}"));
                }
                if o.is_none() {
                    if let Place::Entry { insert, .. } = &mut place {
                        *insert = true;
                    }
                }
                Ok(Expr { ty, kind: E::Assign { place: Box::new(place), op: template, value } })
            }
            Access::Prop { object, get, set, .. } => {
                let Some(set) = set else { return err(pos, "this property has no 'set'") };
                if o.is_some() && get.is_none() {
                    return err(pos, "this property has no 'get'");
                }
                let is_struct = matches!(object.kind, E::Addr(_));
                let get = get.map(|g| self.target(&g, is_struct));
                let set = self.target(&set, is_struct);
                Ok(Expr { ty, kind: E::SetProp { object: Box::new(object), get, set, op: template, value } })
            }
            Access::Value(_) => err(pos, "this cannot be assigned to"),
        }
    }

    /// Chooses among overloads and returns the converted arguments.
    pub fn pick(&mut self, candidates: &[Method], args: &[ast::Expr], ctx: &mut Ctx, pos: Pos, what: &str) -> Res<(Method, Vec<Expr>)> {
        let mut known = Vec::new();
        for a in args {
            known.push(if is_flexible(a) || is_contextual(a) { None } else { Some(self.check(a, None, ctx)?.ty) });
        }
        let mut matches: Vec<(u32, usize)> = Vec::new();
        for (i, m) in candidates.iter().enumerate() {
            if m.params.len() != args.len() {
                continue;
            }
            // With one candidate, let the final check give the precise error.
            if candidates.len() == 1 {
                matches.push((0, i));
                continue;
            }
            let cost: Option<u32> = m
                .params
                .iter()
                .enumerate()
                .map(|(n, &p)| match known[n] {
                    Some(t) => self.cost(t, p),
                    None => self.context_cost(&args[n], p),
                })
                .sum();
            if let Some(c) = cost {
                matches.push((c, i));
            }
        }
        matches.sort_unstable();
        let best = match matches.as_slice() {
            [] => return err(pos, format!("no version of '{what}' takes these arguments")),
            [a, b, ..] if a.0 == b.0 => return err(pos, format!("call to '{what}' is ambiguous")),
            [a, ..] => a.1,
        };
        let m = candidates[best].clone();
        let mut out = Vec::new();
        for (a, &p) in args.iter().zip(&m.params) {
            out.push(self.require(a, p, ctx)?);
        }
        Ok((m, out))
    }

    fn context_cost(&self, a: &ast::Expr, param: Ty) -> Option<u32> {
        let (target, extra) = match self.t.kind(param) {
            TK::Opt(i) => (*i, 1),
            _ => (param, 0),
        };
        let fits = match &a.kind {
            A::Null => (self.is_ref(param) || extra == 1).then_some(0),
            A::List(_) => matches!(self.t.kind(target), TK::Array(..) | TK::Dict(..)).then_some(0),
            A::Map(_) => matches!(self.t.kind(target), TK::Dict(..)).then_some(0),
            A::Call(..) if is_contextual(a) => matches!(self.t.kind(target), TK::Result(..)).then_some(0),
            _ if has_float(a) => match target {
                DOUBLE => Some(0),
                FLOAT | DECIMAL => Some(1),
                _ => None,
            },
            _ => self.t.is_int(target).then(|| u32::from(target != INT)),
        };
        if matches!(a.kind, A::Null) { fits } else { fits.map(|c| c + extra) }
    }

    /// C gets a plain function pointer, so it cannot carry captured values.
    fn callbacks_for_c(&mut self, params: &[Ty], args: &mut [Expr], pos: Pos) -> Res<()> {
        for (arg, &ty) in args.iter_mut().zip(params) {
            let TK::Fn(inner, out) = self.t.kind(ty).clone() else { continue };
            let code = match &arg.kind {
                E::Lit(s) if s == "0" => continue,
                E::Closure(code, captured) if captured.is_empty() => code.clone(),
                _ => return err(pos, "C needs a named function, or a lambda that uses no outer variables"),
            };
            if !self.callbacks.iter().any(|c| c.0 == code) {
                self.callbacks.push((code.clone(), inner, out));
            }
            *arg = lit(ty, format!("cb_{code}"));
        }
        Ok(())
    }

    fn variant(&mut self, n: usize, name: &str, args: &[ast::Expr], ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        let Some(tag) = self.noms[n].values.iter().position(|v| v.0 == name) else {
            return err(pos, format!("'{}' has no value '{name}'", self.noms[n].name));
        };
        let Some(types) = self.noms[n].payloads.get(tag).cloned() else {
            return err(pos, format!("'{name}' carries no data"));
        };
        if types.len() != args.len() {
            return err(pos, format!("'{name}' carries {} value(s)", types.len()));
        }
        let mut list = Vec::new();
        for (a, t) in args.iter().zip(types) {
            list.push(self.require(a, t, ctx)?);
        }
        Ok(Expr { ty: self.noms[n].ty, kind: E::Variant { nom: n, tag, args: list } })
    }

    fn type_test(&mut self, value: &ast::Expr, te: &ast::TypeExpr, is: bool, ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        let x = self.check(value, None, ctx)?;
        let target = self.resolve(te, ctx)?;
        let object = |t: Ty| matches!(self.kind_of(t), Some(Kind::Class | Kind::Interface));
        if !object(x.ty) || !object(target) {
            return err(pos, "'is' and 'as' work between classes and interfaces");
        }
        let n = self.nom_of(target).expect("checked");
        self.tested.insert(n);
        if is {
            return Ok(op(BOOL, format!("oo_is{n}({{0}})"), vec![x]));
        }
        let t = self.opt(target, pos)?;
        let code = format!("({{ void *oo_o = {{0}}; T{t} oo_r = {{.has = 0}}; if (oo_is{n}(oo_o)) {{ oo_r.has = 1; oo_r.v = oo_o; }} oo_r; }})");
        Ok(op(t, code, vec![x]))
    }

    fn names_function(&self, name: &str, ctx: &Ctx) -> bool {
        let full = self.qualify(&self.funcs, name, ctx.file);
        let member = ctx.class.map_or(false, |c| {
            self.layout(c).iter().any(|f| f.name == name) || !self.methods(c, &format!("get.{name}")).is_empty()
        });
        self.funcs.contains_key(&full) && self.local(ctx, name).is_none() && !member && !self.globals.contains_key(name)
    }

    /// A named function used as a value.
    fn function_value(&mut self, name: &str, want: Option<Ty>, ctx: &Ctx, pos: Pos) -> Res<Expr> {
        let full = self.qualify(&self.funcs, name, ctx.file);
        let list = self.funcs[&full].clone();
        let fits = |m: &Method, t: &Types| match want.map(|w| t.kind(w)) {
            Some(TK::Fn(p, r)) => *p == m.params && *r == m.ret,
            _ => list.len() == 1,
        };
        let Some((m, file)) = list.iter().find(|(m, _)| fits(m, &self.t)).cloned() else {
            return err(pos, format!("no version of '{name}' has the wanted type"));
        };
        self.visible(file, m.export, ctx.file, &full, pos)?;
        let ty = self.t.intern(TK::Fn(m.params.clone(), m.ret));
        let thunk = format!("thunk_{}", m.cname);
        if self.thunks.insert(thunk.clone()) {
            let mut params = vec![("oo_env".to_string(), POINTER)];
            let mut args = Vec::new();
            for (i, &t) in m.params.iter().enumerate() {
                params.push((format!("a{i}"), t));
                args.push(lit(t, format!("a{i}")));
            }
            let run = call(&m.cname, m.ret, args);
            let stmt = if m.ret == VOID { ir::Stmt::Expr(run) } else { ir::Stmt::Return(Some(run)) };
            self.out.push(ir::Func { name: thunk.clone(), params, ret: m.ret, body: vec![stmt] });
            self.closures.push((thunk.clone(), Vec::new()));
        }
        Ok(Expr { ty, kind: E::Closure(thunk, Vec::new()) })
    }

    fn lambda(
        &mut self,
        params: &[(String, ast::TypeExpr, Pos)],
        ret: &ast::TypeExpr,
        body: &[ast::Stmt],
        ctx: &mut Ctx,
        pos: Pos,
    ) -> Res<Expr> {
        let ret = self.resolve(ret, ctx)?;
        let fname = format!("lambda{}", self.id());
        let mut inner = Ctx::new(ctx.file);
        inner.env = ctx.env.clone();
        inner.class = ctx.class;
        inner.ret = ret;
        inner.outer = ctx.outer.clone();
        for scope in &ctx.scopes {
            inner.outer.extend(scope.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        // Objects are references, so `self` can be captured. Structs cannot.
        let me = ctx.class.filter(|&c| ctx.has_self && self.noms[c].kind == Kind::Class).map(|c| self.noms[c].ty);
        inner.has_self = me.is_some();

        let mut types = Vec::new();
        let mut list = vec![("oo_env".to_string(), POINTER)];
        for (name, te, ppos) in params {
            let t = self.resolve(te, ctx)?;
            types.push(t);
            list.push((self.declare(&mut inner, name, t, None, *ppos)?, t));
        }
        let before = self.errors.len();
        let mut code = self.block(body, &mut inner)?;
        if ret != VOID && !super::stmt::diverges(&code) && self.errors.len() == before {
            return err(pos, "this function does not return a value on every path");
        }

        let mut values = Vec::new();
        let mut captured = Vec::new();
        if let Some(ty) = me {
            captured.push(("self".to_string(), ty));
            values.push(lit(ty, "self"));
        }
        for (name, cname, ty) in std::mem::take(&mut inner.captures) {
            // Looking it up here also captures it into an enclosing lambda.
            values.push(self.check(&ast::Expr { kind: A::Name(name), pos }, None, ctx)?);
            captured.push((cname, ty));
        }
        let env = captured.iter().enumerate().map(|(i, (name, t))| {
            ir::Stmt::Let(name.clone(), *t, Some(lit(*t, format!("((struct env_{fname} *)oo_env)->c{i}"))))
        });
        code = env.chain(code).collect();
        self.closures.push((fname.clone(), captured.iter().map(|c| c.1).collect()));
        self.out.push(ir::Func { name: fname.clone(), params: list, ret, body: code });
        let ty = self.t.intern(TK::Fn(types, ret));
        Ok(Expr { ty, kind: E::Closure(fname, values) })
    }

    fn apply(&mut self, f: Expr, args: &[ast::Expr], ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        let TK::Fn(params, ret) = self.t.kind(f.ty).clone() else {
            return err(pos, format!("'{}' is not a function", self.show(f.ty)));
        };
        if params.len() != args.len() {
            return err(pos, format!("this function takes {} argument(s)", params.len()));
        }
        let mut list = Vec::new();
        for (a, &p) in args.iter().zip(&params) {
            list.push(self.require(a, p, ctx)?);
        }
        let f = op(f.ty, format!("oo_nn({{0}}, {})", pos.at()), vec![f]);
        Ok(Expr { ty: ret, kind: E::Apply(Box::new(f), list) })
    }

    fn call_name(&mut self, name: &str, args: &[ast::Expr], want: Option<Ty>, ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        // A local holding a function hides anything else of that name.
        if self.local(ctx, name).map_or(false, |l| matches!(self.t.kind(l.ty), TK::Fn(..))) {
            let f = self.check(&ast::Expr { kind: A::Name(name.into()), pos }, None, ctx)?;
            return self.apply(f, args, ctx, pos);
        }
        let one = |n: usize| if args.len() == n { Ok(()) } else { err(pos, format!("'{name}' takes {n} argument(s)")) };
        match name {
            "this" | "super" => return err(pos, format!("'{name}(...)' must be the first statement of a constructor")),
            "assert" => {
                one(1)?;
                let c = self.require(&args[0], BOOL, ctx)?;
                return Ok(op(VOID, format!("oo_assert({{0}}, {})", pos.at()), vec![c]));
            }
            "print" | "write" if name == "print" || (!self.funcs.contains_key(name) && ctx.class.map_or(true, |c| self.methods(c, name).is_empty())) => {
                one(1)?;
                let x = self.check(&args[0], None, ctx)?;
                let template = match self.nom_of(x.ty) {
                    Some(n) if !self.noms[n].payloads.is_empty() => {
                        format!("oo_print_str(oo_enum{n}(((oo_obj *)oo_nn({{0}}, {}))->id))", pos.at())
                    }
                    Some(n) if self.noms[n].kind == Kind::Enum => format!("oo_print_str(oo_enum{n}({{0}}))"),
                    _ if self.t.is_numeric(x.ty) || matches!(x.ty, BOOL | CHAR | STR) => {
                        format!("oo_print_{}({{0}})", self.tag(x.ty))
                    }
                    _ => return err(pos, format!("cannot print '{}'", self.show(x.ty))),
                };
                let template = if name == "write" {
                    format!("(oo_no_newline = true, {template}, oo_no_newline = false)")
                } else {
                    template
                };
                return Ok(op(VOID, template, vec![x]));
            }
            _ => {}
        }
        // A method of the current type comes before a free function.
        if let Some(c) = ctx.class {
            let found = self.methods(c, name);
            if !found.is_empty() {
                let usable: Vec<Method> = found.into_iter().filter(|m| self.accessible(m.export, m.private, m.owner, ctx)).collect();
                if usable.is_empty() {
                    return err(pos, format!("'{name}' is private to a parent class"));
                }
                let (m, mut args) = self.pick(&usable, args, ctx, pos, name)?;
                if m.is_static {
                    return Ok(call(&m.cname, m.ret, args));
                }
                let me = self.self_expr(ctx, pos)?;
                let is_struct = self.noms[c].kind == Kind::Struct;
                let me = match me.kind {
                    E::Load(p) => Expr { ty: me.ty, kind: E::Addr(p) },
                    kind => Expr { ty: me.ty, kind },
                };
                let f = self.target(&m, is_struct);
                args.insert(0, me);
                return Ok(call(&f, m.ret, args));
            }
        }
        let full = self.qualify(&self.funcs, name, ctx.file);
        if let Some(list) = self.funcs.get(&full).cloned() {
            let mut usable = Vec::new();
            let mut hidden = None;
            for (m, file) in list {
                match self.visible(file, m.export, ctx.file, name, pos) {
                    Ok(()) => usable.push(m),
                    Err(e) => hidden = Some(e),
                }
            }
            if usable.is_empty() {
                return Err(hidden.expect("some function exists"));
            }
            let (m, mut args) = self.pick(&usable, args, ctx, pos, name)?;
            if self.externs.iter().any(|x| x.name == m.cname) {
                self.callbacks_for_c(&m.params, &mut args, pos)?;
            }
            return Ok(call(&m.cname, m.ret, args));
        }
        // A field or global holding a function.
        let field = ctx.class.and_then(|c| self.layout(c).into_iter().find(|f| f.name == name).map(|f| f.ty));
        let global = self.globals.get(&self.qualify(&self.globals, name, ctx.file)).map(|g| g.ty);
        if field.or(global).map_or(false, |t| matches!(self.t.kind(t), TK::Fn(..))) {
            let f = self.check(&ast::Expr { kind: A::Name(name.into()), pos }, None, ctx)?;
            return self.apply(f, args, ctx, pos);
        }
        if self.templates.contains_key(&self.qualify(&self.templates, name, ctx.file)) {
            return err(pos, format!("say which types to use, as in '{name}<int>(...)'"));
        }
        if let Some(x) = self.library_call(name, args, ctx, pos)? {
            return Ok(x);
        }
        if name == "ok" || name == "err" {
            let target = want.map(|w| self.t.kind(w).clone());
            let Some(TK::Result(v, er)) = target else {
                return err(pos, format!("'{name}(...)' can only be used where a 'Result' is expected"));
            };
            let t = want.expect("checked");
            return Ok(if name == "err" {
                one(1)?;
                let x = self.require(&args[0], er, ctx)?;
                op(t, format!("((T{t}){{.ok = 0, .e = {{0}}}})"), vec![x])
            } else if v == VOID {
                one(0)?;
                lit(t, format!("((T{t}){{.ok = 1}})"))
            } else {
                one(1)?;
                let x = self.require(&args[0], v, ctx)?;
                op(t, format!("((T{t}){{.ok = 1, .v = {{0}}}})"), vec![x])
            });
        }
        if let Some(why) = self.ast.c_problems.get(name) {
            return err(pos, format!("'{name}' {why}"));
        }
        err(pos, format!("unknown function '{name}'"))
    }

    fn method(&mut self, base: &ast::Expr, name: &str, args: &[ast::Expr], ctx: &mut Ctx, pos: Pos) -> Res<Expr> {
        if let Some(full) = self.namespaced(base, name, ctx) {
            return self.call_name(&full, args, None, ctx, pos);
        }
        if let Some(n) = self.static_type(base, ctx)? {
            if self.noms[n].kind == Kind::Enum {
                return self.variant(n, name, args, ctx, pos);
            }
            let found: Vec<Method> = self
                .methods(n, name)
                .into_iter()
                .filter(|m| m.is_static && self.accessible(m.export, m.private, m.owner, ctx))
                .collect();
            let (m, args) = self.pick(&found, args, ctx, pos, name)?;
            return Ok(call(&m.cname, m.ret, args));
        }
        let access = self.access(base, ctx)?;
        let ty = self.access_ty(&access);
        let at = pos.at();

        if let Some(n) = self.nom_of(ty).filter(|&n| self.noms[n].kind != Kind::Enum) {
            self.ensure(n)?;
            let kind = self.noms[n].kind;
            if name == "dispose" && kind != Kind::Struct && args.is_empty() {
                let v = self.value(access, pos)?;
                return Ok(op(VOID, format!("oo_dispose({{0}}, {at})"), vec![v]));
            }
            let found: Vec<Method> = self.methods(n, name).into_iter().filter(|m| !m.is_static).collect();
            if found.is_empty() {
                // It may be a field that holds a function.
                if self.layout(n).iter().any(|f| f.name == name && matches!(self.t.kind(f.ty), TK::Fn(..))) {
                    let member = self.member(access, name, ctx, pos)?;
                    let f = self.value(member, pos)?;
                    return self.apply(f, args, ctx, pos);
                }
                return err(pos, format!("'{}' has no method '{name}'", self.noms[n].name));
            }
            let usable: Vec<Method> = found.into_iter().filter(|m| self.accessible(m.export, m.private, m.owner, ctx)).collect();
            if usable.is_empty() {
                return err(pos, format!("'{name}' is private to '{}'", self.noms[n].name));
            }
            let is_struct = kind == Kind::Struct;
            let me = if is_struct {
                let place = self.to_place(access, pos)?;
                Expr { ty, kind: E::Addr(Box::new(place)) }
            } else {
                let v = self.value(access, pos)?;
                op(ty, format!("oo_nn({{0}}, {at})"), vec![v])
            };
            let (m, mut args) = self.pick(&usable, args, ctx, pos, name)?;
            let f = self.target(&m, is_struct);
            args.insert(0, me);
            return Ok(call(&f, m.ret, args));
        }

        let me = self.value(access, pos)?;
        let arity = |n: usize| if args.len() == n { Ok(()) } else { err(pos, format!("'{name}' takes {n} argument(s)")) };

        if let Some(rest) = name.strip_prefix("to") {
            let target = PRIMITIVES.iter().find(|(p, _)| {
                let mut c = p.chars();
                c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).as_deref() == Some(rest)
            });
            if let Some(&(_, to)) = target.filter(|t| t.1 != STR) {
                arity(0)?;
                return self.convert(me, to, pos);
            }
        }

        if let Some(x) = self.library_method(me.clone(), name, args, ctx, pos)? {
            return Ok(x);
        }
        match (self.t.kind(ty).clone(), name) {
            (TK::Array(el, None), "add") => {
                arity(1)?;
                let v = self.require(&args[0], el, ctx)?;
                Ok(op(VOID, format!("(*(@T{el};*)oo_array_push({{0}}, {at}) = {{1}})"), vec![me, v]))
            }
            (TK::Array(_, None), "removeAt") => {
                arity(1)?;
                let i = self.integer(&args[0], ctx)?;
                Ok(op(VOID, format!("oo_array_remove({{0}}, {{1}}, {at})"), vec![me, i]))
            }
            (TK::Array(_, None), "clear") => {
                arity(0)?;
                Ok(op(VOID, format!("oo_array_clear({{0}}, {at})"), vec![me]))
            }
            (TK::Dict(k, _), "contains" | "remove") => {
                arity(1)?;
                let key = self.require(&args[0], k, ctx)?;
                let cast = if k == STR { "(uint64_t)(uintptr_t)" } else { "(uint64_t)" };
                let f = if name == "contains" { "oo_dict_has" } else { "oo_dict_remove" };
                Ok(op(BOOL, format!("{f}({{0}}, {cast}{{1}}, {at})"), vec![me, key]))
            }
            (TK::Dict(k, v), "keys" | "values") => {
                arity(0)?;
                let el = if name == "keys" { k } else { v };
                let t = self.t.intern(TK::Array(el, None));
                Ok(op(t, format!("{name}{ty}({{0}}, {at})"), vec![me]))
            }
            (TK::Opt(_), "hasValue") => {
                arity(0)?;
                Ok(op(BOOL, "({0}.has != 0)", vec![me]))
            }
            (TK::Opt(v), "value") => {
                arity(0)?;
                Ok(op(v, format!("(oo_need({{0}}.has, \"empty optional has no value\", {at}), {{0}}.v)"), vec![me]))
            }
            (TK::Opt(v), "valueOr") => {
                arity(1)?;
                let d = self.require(&args[0], v, ctx)?;
                Ok(op(v, "({0}.has ? {0}.v : {1})", vec![me, d]))
            }
            (TK::Result(..), "isOk" | "isErr") => {
                arity(0)?;
                Ok(op(BOOL, if name == "isOk" { "({0}.ok != 0)" } else { "({0}.ok == 0)" }, vec![me]))
            }
            (TK::Result(v, _), "value") => {
                arity(0)?;
                let check = format!("oo_need({{0}}.ok, \"value() called on an error result\", {at})");
                Ok(if v == VOID { op(VOID, check, vec![me]) } else { op(v, format!("({check}, {{0}}.v)"), vec![me]) })
            }
            (TK::Result(_, er), "error") => {
                arity(0)?;
                Ok(op(er, format!("(oo_need(!{{0}}.ok, \"error() called on an ok result\", {at}), {{0}}.e)"), vec![me]))
            }
            (TK::Result(v, _), "valueOr") if v != VOID => {
                arity(1)?;
                let d = self.require(&args[0], v, ctx)?;
                Ok(op(v, "({0}.ok ? {0}.v : {1})", vec![me, d]))
            }
            (TK::Float | TK::Double, "sqrt" | "floor" | "ceil" | "round") => {
                arity(0)?;
                let f = if ty == FLOAT { "f" } else { "" };
                Ok(op(ty, format!("__builtin_{name}{f}({{0}})"), vec![me]))
            }
            (TK::Float | TK::Double, "abs") => {
                arity(0)?;
                let f = if ty == FLOAT { "f" } else { "" };
                Ok(op(ty, format!("__builtin_fabs{f}({{0}})"), vec![me]))
            }
            (TK::Float | TK::Double, "trunc") => {
                arity(0)?;
                let f = if ty == FLOAT { "f" } else { "" };
                Ok(op(ty, format!("__builtin_trunc{f}({{0}})"), vec![me]))
            }
            (TK::Decimal, "trunc" | "floor" | "ceil" | "round") => {
                arity(0)?;
                Ok(op(ty, format!("oo_dec_{name}({{0}}, {at})"), vec![me]))
            }
            (TK::Int { signed: true, .. } | TK::Decimal, "abs") => {
                arity(0)?;
                let tag = self.tag(ty);
                Ok(op(ty, format!("({{0}} < 0 ? oo_sub_{tag}(0, {{0}}, {at}) : {{0}})"), vec![me]))
            }
            _ => err(pos, format!("'{}' has no method '{name}'", self.show(ty))),
        }
    }

    fn convert(&mut self, x: Expr, to: Ty, pos: Pos) -> Res<Expr> {
        let from = x.ty;
        let at = pos.at();
        let sign = |t: Ty| if matches!(self.t.kind(t), TK::Int { signed: false, .. }) { "u" } else { "i" };
        let is_enum = self.kind_of(from) == Some(Kind::Enum) && !self.is_tagged(from);
        let template = if (self.t.is_int(from) || is_enum) && self.t.is_int(to) || from == CHAR && self.t.is_int(to) {
            let s = if from == CHAR { "u" } else { sign(from) };
            format!("oo_{s}_to_{}({{0}}, {at})", self.tag(to))
        } else if self.t.is_int(from) && to == CHAR {
            format!("oo_{}_to_char({{0}}, {at})", sign(from))
        } else if self.t.is_real(from) && self.t.is_int(to) {
            format!("oo_f_to_{}({{0}}, {at})", self.tag(to))
        } else if from == DOUBLE && to == FLOAT {
            format!("oo_f64_to_f32({{0}}, {at})")
        } else if (self.t.is_int(from) || self.t.is_real(from)) && self.t.is_real(to) || from == to && self.t.is_numeric(from) {
            format!("((@T{to};){{0}})")
        } else if self.t.is_int(from) && to == DECIMAL {
            format!("oo_{}_to_dec({{0}}, {at})", sign(from))
        } else if self.t.is_real(from) && to == DECIMAL {
            format!("oo_f_to_dec({{0}}, {at})")
        } else if from == DECIMAL && self.t.is_real(to) {
            format!("((@T{to};)((double){{0}} / 1000000.0))")
        } else if from == DECIMAL && self.t.is_int(to) {
            format!("oo_i_to_{}(oo_dec_whole({{0}}, {at}), {at})", self.tag(to))
        } else {
            return err(pos, format!("cannot convert '{}' to '{}'", self.show(from), self.show(to)));
        };
        Ok(op(to, template, vec![x]))
    }
}

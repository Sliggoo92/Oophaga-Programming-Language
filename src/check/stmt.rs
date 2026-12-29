//! Statements. `match`, `for` and `foreach` become plain branches and loops.

use super::expr::{default_of, op};
use super::*;
use crate::ast::{ExprKind as A, Kind, Stmt as S};
use crate::ir::Stmt as I;

/// True if a `break` here would leave the enclosing loop.
fn breaks(body: &[I]) -> bool {
    body.iter().any(|s| match s {
        I::Break => true,
        I::Block(b) => breaks(b),
        I::If(_, a, b) => breaks(a) || breaks(b),
        _ => false,
    })
}

/// True if control can never run past the end of these statements.
pub fn diverges(body: &[I]) -> bool {
    body.iter().any(|s| match s {
        I::Return(_) => true,
        I::Block(b) => diverges(b),
        I::If(_, a, b) => diverges(a) && diverges(b),
        I::Loop { forever, body, .. } => *forever && !breaks(body),
        _ => false,
    })
}

/// Where a statement starts, if it has code of its own.
fn position(s: &S) -> Option<Pos> {
    Some(match s {
        S::Var(d) => d.pos,
        S::Expr(e) | S::If(e, ..) | S::While(e, _) => e.pos,
        S::For { pos, .. } | S::Foreach { pos, .. } | S::Match { pos, .. } => *pos,
        S::Break(p) | S::Continue(p) | S::Return(_, p) | S::Defer(_, p) => *p,
        S::Block(_) | S::DoWhile(..) => return None,
    })
}

/// The number behind an integer or character literal.
fn constant(e: &ast::Expr) -> Option<i128> {
    match &e.kind {
        A::Int(v) => Some(*v as i128),
        A::Char(c) => Some(*c as i128),
        A::Neg(a) => match a.kind {
            A::Int(v) => Some(-(v as i128)),
            _ => None,
        },
        _ => None,
    }
}

fn var(name: &str, ty: Ty) -> Expr {
    Expr { ty, kind: E::Load(Box::new(Place::Var(name.into()))) }
}

impl<'a> Checker<'a> {
    pub fn block(&mut self, body: &[ast::Stmt], ctx: &mut Ctx) -> Res<Vec<I>> {
        ctx.scopes.push(HashMap::new());
        let mut out = Vec::new();
        for s in body {
            let line = position(s);
            match self.stmt(s, ctx) {
                Ok(i) => {
                    out.extend(line.map(|p| I::Line(p.at())));
                    out.push(i);
                }
                Err(e) => {
                    if self.errors.len() < 20 && !self.errors.iter().any(|x| x.msg == e.msg && x.pos.at() == e.pos.at()) {
                        self.errors.push(e);
                    }
                }
            }
        }
        ctx.scopes.pop();
        Ok(out)
    }

    fn loop_body(&mut self, body: &[ast::Stmt], ctx: &mut Ctx) -> Res<Vec<I>> {
        ctx.loops += 1;
        let r = self.block(body, ctx);
        ctx.loops -= 1;
        r
    }

    fn stmt(&mut self, s: &ast::Stmt, ctx: &mut Ctx) -> Res<I> {
        match s {
            S::Var(d) => {
                let ty = self.resolve(&d.ty, ctx)?;
                // Checked before declaring, so a variable cannot use itself.
                let value = match &d.init {
                    Some(e) => match self.require(e, ty, ctx) {
                        Ok(v) => v,
                        // Declare it anyway, so later uses do not add noise.
                        Err(problem) => {
                            self.declare(ctx, &d.name, ty, None, d.pos)?;
                            return Err(problem);
                        }
                    },
                    None if matches!(self.t.kind(ty), TK::Result(..)) => return err(d.pos, "a 'Result' variable needs a value"),
                    None if self.is_tagged(ty) => return err(d.pos, "a variable of an enum that carries data needs a value"),
                    None => default_of(ty),
                };
                let cname = self.declare(ctx, &d.name, ty, d.is_const.then_some("constant"), d.pos)?;
                Ok(I::Let(cname, ty, Some(value)))
            }
            S::Expr(e) => {
                let x = self.check(e, None, ctx)?;
                if matches!(self.t.kind(x.ty), TK::Result(..)) && !matches!(e.kind, A::Assign(..)) {
                    return err(e.pos, "this returns a 'Result', which must be handled");
                }
                Ok(I::Expr(x))
            }
            S::Block(b) => Ok(I::Block(self.block(b, ctx)?)),
            S::If(c, a, b) => {
                let c = self.require(c, BOOL, ctx)?;
                Ok(I::If(c, self.block(a, ctx)?, self.block(b, ctx)?))
            }
            S::While(c, body) => {
                let forever = matches!(c.kind, A::Bool(true));
                let c = self.require(c, BOOL, ctx)?;
                let head = if forever { vec![] } else { vec![I::ExitIf(op(BOOL, "(!{0})", vec![c]))] };
                Ok(I::Loop { head, body: self.loop_body(body, ctx)?, tail: vec![], forever })
            }
            S::DoWhile(body, c) => {
                let body = self.loop_body(body, ctx)?;
                let c = self.require(c, BOOL, ctx)?;
                let tail = vec![I::ExitIf(op(BOOL, "(!{0})", vec![c]))];
                Ok(I::Loop { head: vec![], body, tail, forever: false })
            }
            S::For { var: name, ty, start, end, body, pos } => {
                let ty = self.resolve(ty, ctx)?;
                if !self.t.is_int(ty) {
                    return err(*pos, "a 'for' counter must be an integer");
                }
                let start = self.require(start, ty, ctx)?;
                let end = self.require(end, ty, ctx)?;
                ctx.scopes.push(HashMap::new());
                let i = self.declare(ctx, name, ty, Some("loop counter"), *pos)?;
                let body = self.loop_body(body, ctx)?;
                ctx.scopes.pop();
                let last = format!("end{}", self.id());
                let done = I::ExitIf(op(BOOL, "({0} == {1})", vec![var(&i, ty), var(&last, ty)]));
                let step = I::Expr(op(ty, format!("{i}++"), vec![]));
                let test = op(BOOL, "({0} <= {1})", vec![var(&i, ty), var(&last, ty)]);
                let run = I::Loop { head: vec![], body, tail: vec![done, step], forever: false };
                Ok(I::Block(vec![I::Let(i, ty, Some(start)), I::Let(last, ty, Some(end)), I::If(test, vec![run], vec![])]))
            }
            S::Foreach { var: name, ty, source, body, pos } => {
                let ty = self.resolve(ty, ctx)?;
                let src = self.check(source, None, ctx)?;
                let at = pos.at();
                let (elem, src) = match *self.t.kind(src.ty) {
                    TK::Array(el, _) => (el, src),
                    TK::Dict(k, _) => {
                        let t = self.t.intern(TK::Array(k, None));
                        let id = src.ty;
                        (k, op(t, format!("keys{id}({{0}}, {at})"), vec![src]))
                    }
                    TK::Str => {
                        let t = self.t.intern(TK::Array(CHAR, None));
                        (CHAR, op(t, format!("oo_str_chars({{0}}, {at})"), vec![src]))
                    }
                    _ => return err(source.pos, format!("cannot loop over '{}'", self.show(src.ty))),
                };
                let item = self.id();
                let (list, index) = (format!("list{item}"), format!("index{item}"));
                let list_ty = src.ty;
                ctx.scopes.push(HashMap::new());
                let x = self.declare(ctx, name, ty, Some("'foreach' item"), *pos)?;
                let body = self.loop_body(body, ctx)?;
                ctx.scopes.pop();
                if elem != ty {
                    return err(*pos, format!("the items are '{}', not '{}'", self.show(elem), self.show(ty)));
                }
                let exit = I::ExitIf(op(BOOL, format!("({{0}} >= oo_len({{1}}, {at}))"), vec![var(&index, INT), var(&list, list_ty)]));
                let element = Place::Index(var(&list, list_ty), var(&index, INT), at);
                let get = I::Let(x, ty, Some(Expr { ty, kind: E::Load(Box::new(element)) }));
                let step = I::Expr(op(INT, format!("{index}++"), vec![]));
                let zero = Expr { ty: INT, kind: E::Lit("0".into()) };
                let run = I::Loop { head: vec![exit, get], body, tail: vec![step], forever: false };
                Ok(I::Block(vec![I::Let(list, list_ty, Some(src)), I::Let(index, INT, Some(zero)), run]))
            }
            S::Match { subject, cases, default, pos } => self.match_stmt(subject, cases, default.as_deref(), ctx, *pos),
            S::Break(pos) | S::Continue(pos) => {
                if ctx.loops == 0 {
                    return err(*pos, "'break' and 'continue' only work inside a loop");
                }
                Ok(if matches!(s, S::Break(_)) { I::Break } else { I::Continue })
            }
            S::Return(value, pos) => {
                if ctx.in_defer {
                    return err(*pos, "'return' is not allowed inside 'defer'");
                }
                let ret = ctx.ret;
                match value {
                    None if ret == VOID => Ok(I::Return(None)),
                    None => err(*pos, format!("this function must return '{}'", self.show(ret))),
                    Some(v) if ret == VOID => err(v.pos, "a 'void' function cannot return a value"),
                    Some(v) => Ok(I::Return(Some(self.require(v, ret, ctx)?))),
                }
            }
            S::Defer(inner, pos) => {
                if ctx.in_defer {
                    return err(*pos, "'defer' cannot be nested");
                }
                let loops = std::mem::replace(&mut ctx.loops, 0);
                ctx.in_defer = true;
                ctx.scopes.push(HashMap::new());
                let inner = self.stmt(inner, ctx);
                ctx.scopes.pop();
                ctx.in_defer = false;
                ctx.loops = loops;
                Ok(I::Defer(Box::new(inner?)))
            }
        }
    }

    fn match_stmt(
        &mut self,
        subject: &ast::Expr,
        cases: &[(Vec<ast::Expr>, Vec<ast::Stmt>)],
        default: Option<&[ast::Stmt]>,
        ctx: &mut Ctx,
        pos: Pos,
    ) -> Res<I> {
        let value = self.check(subject, None, ctx)?;
        let ty = value.ty;
        let tmp = format!("subject{}", self.id());
        let kind = self.t.kind(ty).clone();
        let data_nom = match kind {
            TK::Nom(n) if !self.noms[n].payloads.is_empty() => Some(n),
            _ => None,
        };
        let enum_nom = match kind {
            TK::Nom(n) if self.noms[n].kind == Kind::Enum => Some(n),
            _ => None,
        };
        let tagged = matches!(kind, TK::Opt(_) | TK::Result(..));
        if !(self.t.is_int(ty) || matches!(ty, CHAR | STR | BOOL) || enum_nom.is_some() || tagged) {
            return err(subject.pos, format!("cannot match on '{}'", self.show(ty)));
        }

        let mut seen = HashSet::new();
        // Integer and character values already covered, as inclusive spans.
        let mut spans: Vec<(i128, i128)> = Vec::new();
        let mut arms: Vec<(Expr, Vec<I>)> = Vec::new();
        for (patterns, body) in cases {
            ctx.scopes.push(HashMap::new());
            let mut bind = Vec::new();
            let mut tests = Vec::new();
            for p in patterns {
                let (key, test) = if let Some(n) = data_nom {
                    // `case Expr.Add(left, right)`
                    let (base, name, args): (&ast::Expr, &str, &[ast::Expr]) = match &p.kind {
                        A::Method(base, name, args) => (base, name, args),
                        A::Field(base, name) => (base, name, &[]),
                        _ => return err(p.pos, "write the case as 'Enum.Value' or 'Enum.Value(names)'"),
                    };
                    let short = self.noms[n].name.clone();
                    let written = match &base.kind {
                        A::Name(s) => Some(s.clone()),
                        A::Field(a, b) => match &a.kind {
                            A::Name(a) => Some(format!("{a}.{b}")),
                            _ => None,
                        },
                        _ => None,
                    };
                    if !written.map_or(false, |w| short == w || short.ends_with(&format!(".{w}"))) {
                        return err(p.pos, format!("expected a value of '{short}'"));
                    }
                    let Some(tag) = self.noms[n].values.iter().position(|v| v.0 == name) else {
                        return err(p.pos, format!("'{short}' has no value '{name}'"));
                    };
                    let types = self.noms[n].payloads[tag].clone();
                    if types.len() != args.len() {
                        return err(p.pos, format!("'{name}' carries {} value(s); name each one, or use '_'", types.len()));
                    }
                    for (i, (a, &t)) in args.iter().zip(&types).enumerate() {
                        let A::Name(binder) = &a.kind else { return err(a.pos, "expected a name") };
                        if binder == "_" {
                            continue;
                        }
                        if patterns.len() != 1 {
                            return err(a.pos, "a case that names data must be alone");
                        }
                        let cname = self.declare(ctx, binder, t, None, a.pos)?;
                        let get = op(t, format!("((struct E{n}_{tag} *){{0}})->c{i}"), vec![var(&tmp, ty)]);
                        bind.push(I::Let(cname, t, Some(get)));
                    }
                    let test = format!("(((oo_obj *)oo_nn({{0}}, {}))->id == {tag})", p.pos.at());
                    (name.to_string(), op(BOOL, test, vec![var(&tmp, ty)]))
                } else if tagged {
                    // `case ok(v)`, `case err(e)`, `case some(x)`, `case null`
                    let (name, args): (&str, &[ast::Expr]) = match &p.kind {
                        A::Call(n, a) => (n, a),
                        A::Null => ("null", &[]),
                        _ => ("", &[]),
                    };
                    let (field, inner, test) = match (&kind, name) {
                        (TK::Result(v, _), "ok") => ("v", *v, "({0}.ok != 0)"),
                        (TK::Result(_, e), "err") => ("e", *e, "({0}.ok == 0)"),
                        (TK::Opt(v), "some") => ("v", *v, "({0}.has != 0)"),
                        (TK::Opt(_), "null") => ("", VOID, "({0}.has == 0)"),
                        _ => return err(p.pos, "use 'ok(x)' and 'err(e)' for a Result, 'some(x)' and 'null' for an optional"),
                    };
                    match args {
                        [] if inner == VOID => {}
                        [ast::Expr { kind: A::Name(n), pos: npos }] if inner != VOID && patterns.len() == 1 => {
                            let cname = self.declare(ctx, n, inner, None, *npos)?;
                            let get = op(inner, format!("{{0}}.{field}"), vec![var(&tmp, ty)]);
                            bind.push(I::Let(cname, inner, Some(get)));
                        }
                        _ => return err(p.pos, "expected one name in the pattern, alone in its 'case'"),
                    }
                    (name.to_string(), op(BOOL, test, vec![var(&tmp, ty)]))
                } else if let A::Range(lo, hi) = &p.kind {
                    if !(self.t.is_int(ty) || ty == CHAR) {
                        return err(p.pos, "ranges work with integers and characters");
                    }
                    let (Some(a), Some(b)) = (constant(lo), constant(hi)) else {
                        return err(p.pos, "both ends of a range must be literals");
                    };
                    if a > b {
                        return err(p.pos, "a range starts with its smaller end");
                    }
                    if spans.iter().any(|&(x, y)| a <= y && x <= b) {
                        return err(p.pos, "this range overlaps an earlier 'case'");
                    }
                    spans.push((a, b));
                    let low = self.require(lo, ty, ctx)?;
                    let high = self.require(hi, ty, ctx)?;
                    let test = op(BOOL, "({0} >= {1} && {0} <= {2})", vec![var(&tmp, ty), low, high]);
                    (format!("{a}..{b}"), test)
                } else {
                    if let Some(v) = constant(p).filter(|_| self.t.is_int(ty) || ty == CHAR) {
                        if spans.iter().any(|&(x, y)| x <= v && v <= y) {
                            return err(p.pos, "duplicate 'case' value");
                        }
                        spans.push((v, v));
                    }
                    let literal = match &p.kind {
                        A::Int(_) | A::Str(_) | A::Char(_) | A::Bool(_) => true,
                        A::Neg(a) => matches!(a.kind, A::Int(_)),
                        A::Field(..) => enum_nom.is_some(),
                        _ => false,
                    };
                    if !literal {
                        return err(p.pos, "a 'case' value must be a literal or an enum value");
                    }
                    let v = self.require(p, ty, ctx)?;
                    let E::Lit(key) = v.kind.clone() else { return err(p.pos, "a 'case' value must be constant") };
                    let test = if ty == STR { "(oo_strcmp({0}, {1}) == 0)" } else { "({0} == {1})" };
                    (key, op(BOOL, test, vec![var(&tmp, ty), v]))
                };
                if !seen.insert(key) {
                    return err(p.pos, "duplicate 'case' value");
                }
                tests.push(test);
            }
            bind.extend(self.block(body, ctx)?);
            ctx.scopes.pop();
            let test = tests
                .into_iter()
                .reduce(|a, b| Expr { ty: BOOL, kind: E::Or(a.into(), b.into()) })
                .expect("a case has a value");
            arms.push((test, bind));
        }

        let complete = match (&kind, enum_nom) {
            (_, Some(n)) => seen.len() == self.noms[n].values.len(),
            (TK::Bool | TK::Opt(_) | TK::Result(..), _) => seen.len() == 2,
            _ => false,
        };
        // Enums, booleans, optionals and results must cover every possibility.
        if default.is_none() && !complete && (enum_nom.is_some() || tagged || ty == BOOL) {
            return err(pos, "this match does not cover every case; add the missing ones or 'else'");
        }
        let mut rest = match default {
            Some(d) => self.block(d, ctx)?,
            None if complete => arms.pop().map_or_else(Vec::new, |(_, body)| vec![I::Block(body)]),
            None => Vec::new(),
        };
        for (test, body) in arms.into_iter().rev() {
            rest = vec![I::If(test, body, rest)];
        }
        rest.insert(0, I::Let(tmp, ty, Some(value)));
        Ok(I::Block(rest))
    }
}

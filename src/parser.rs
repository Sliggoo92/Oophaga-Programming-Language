//! Recursive descent parser.

use crate::ast::*;
use crate::diag::{err, Pos, Res};
use crate::lexer::{Piece, Tok, Token};

const MAX_DEPTH: u32 = 200;

pub struct Parser {
    toks: Vec<Token>,
    i: usize,
    depth: u32,
    /// Errors already recovered from.
    pub errors: Vec<crate::diag::Error>,
}

fn mk(kind: ExprKind, pos: Pos) -> Expr {
    Expr { kind, pos }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("'{s}'"),
        Tok::Keyword(s) | Tok::Sym(s) => format!("'{s}'"),
        Tok::Int(_) | Tok::Float(_) => "a number".into(),
        Tok::Str(_) | Tok::Interp(_) => "a string".into(),
        Tok::Char(_) => "a character".into(),
        Tok::Eof => "end of file".into(),
    }
}

impl Parser {
    pub fn new(toks: Vec<Token>) -> Self {
        Parser { toks, i: 0, depth: 0, errors: Vec::new() }
    }

    fn tok(&self) -> &Tok {
        &self.toks[self.i].tok
    }
    fn pos(&self) -> Pos {
        self.toks[self.i].pos
    }
    fn bump(&mut self) -> Tok {
        let t = self.toks[self.i].tok.clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }
    /// True if the current token is this keyword or symbol.
    fn at(&self, s: &str) -> bool {
        matches!(self.tok(), Tok::Keyword(k) | Tok::Sym(k) if *k == s)
    }
    fn eat(&mut self, s: &str) -> bool {
        let hit = self.at(s);
        if hit {
            self.bump();
        }
        hit
    }
    fn expect(&mut self, s: &str) -> Res<()> {
        if self.eat(s) {
            Ok(())
        } else {
            err(self.pos(), format!("expected '{s}', found {}", describe(self.tok())))
        }
    }
    fn ident(&mut self) -> Res<String> {
        match self.tok().clone() {
            Tok::Ident(s) => {
                self.bump();
                Ok(s)
            }
            t => err(self.pos(), format!("expected a name, found {}", describe(&t))),
        }
    }
    fn ty(&mut self) -> Res<TypeExpr> {
        self.enter()?;
        let pos = self.pos();
        let mut args = Vec::new();
        let name = if self.eat("(") {
            args.push(self.ty()?);
            self.expect(")")?;
            "()".to_string()
        } else if self.eat("func") {
            self.expect("(")?;
            while !self.at(")") {
                args.push(self.ty()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(")")?;
            self.expect("->")?;
            args.push(self.ty()?);
            "func".to_string()
        } else {
            let mut name = self.ident()?;
            if self.eat(".") {
                name = format!("{name}.{}", self.ident()?);
            }
            name
        };
        if args.is_empty() && self.eat("<") {
            loop {
                args.push(self.ty()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(">")?;
        }
        let mut suffix = Vec::new();
        loop {
            if self.eat("?") {
                suffix.push(Suffix::Optional);
            } else if self.eat("[") {
                let size = match *self.tok() {
                    Tok::Int(n) => {
                        self.bump();
                        Some(n)
                    }
                    _ => None,
                };
                self.expect("]")?;
                suffix.push(Suffix::Array(size));
            } else {
                break;
            }
            if suffix.len() > 16 {
                return err(self.pos(), "type is nested too deeply");
            }
        }
        self.depth -= 1;
        Ok(TypeExpr { name, args, suffix, pos })
    }
    fn enter(&mut self) -> Res<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return err(self.pos(), "code is nested too deeply");
        }
        Ok(())
    }

    /// Parses one file. `import` paths are returned for the loader to follow.
    pub fn file(&mut self, p: &mut Program) -> Res<Vec<Import>> {
        let mut imports = Vec::new();
        while *self.tok() != Tok::Eof {
            if let Err(e) = self.item(p, &mut imports) {
                self.errors.push(e);
                if self.errors.len() >= 20 {
                    break;
                }
                self.depth = 0;
                // Declarations start in the first column by convention.
                loop {
                    self.bump();
                    let top = ["import", "export", "func", "var", "const", "class", "struct", "interface", "enum", "extern"];
                    if *self.tok() == Tok::Eof || self.pos().col == 1 && top.iter().any(|k| self.at(k)) {
                        break;
                    }
                }
            }
        }
        Ok(imports)
    }

    fn string(&mut self, what: &str) -> Res<String> {
        let pos = self.pos();
        match self.bump() {
            Tok::Str(s) => Ok(s),
            _ => err(pos, format!("expected {what} in quotes")),
        }
    }

    fn item(&mut self, p: &mut Program, imports: &mut Vec<Import>) -> Res<()> {
        let pos = self.pos();
        if self.eat("import") {
            let path = self.string("a file path")?;
            let alias = if matches!(self.tok(), Tok::Ident(w) if w == "as") {
                self.bump();
                Some(self.ident()?)
            } else {
                None
            };
            imports.push(Import { path, alias, pos });
            return self.expect(";");
        }
        if self.eat("namespace") {
            let name = self.ident()?;
            if !p.namespaces.is_empty() || !p.types.is_empty() || !p.funcs.is_empty() || !p.globals.is_empty() {
                return err(pos, "'namespace' goes once, before any declaration");
            }
            p.namespaces.push(name);
            return self.expect(";");
        }
        if self.at("private") {
            return err(pos, "'private' is for class and struct members; top-level names are already private to their file");
        }
        let export = self.eat("export");
        if self.eat("extern") {
            if self.at("func") {
                let pos = self.pos();
                let mut f = self.func(true)?;
                if f.body.is_some() || !f.generics.is_empty() {
                    return err(pos, "an extern function has no body or type parameters; end it with ';'");
                }
                f.export = export;
                p.externs.push(f);
                return Ok(());
            }
            let what = self.ident()?;
            let value = self.string("a name")?;
            match what.as_str() {
                "link" if value.chars().all(|c| c.is_ascii_alphanumeric() || "_+.".contains(c) || c == '-') => p.links.push(value),
                "source" if value.ends_with(".c") => p.sources.push(value),
                _ => return err(pos, "expected 'extern func', 'extern link \"name\"' or 'extern source \"file.c\"'"),
            }
            return self.expect(";");
        }
        if self.at("var") || self.at("const") {
            let mut v = self.var_decl(false)?;
            v.export = export;
            p.globals.push(v);
        } else if self.at("func") {
            let mut f = self.func(false)?;
            f.export = export;
            p.funcs.push(f);
        } else if self.at("class") || self.at("struct") || self.at("interface") {
            p.types.push(self.type_decl(export)?);
        } else if self.at("enum") {
            p.types.push(self.enum_decl(export)?);
        } else {
            return err(self.pos(), "expected a declaration such as 'func', 'class' or 'var'");
        }
        Ok(())
    }

    /// Skips the rest of a broken statement or member.
    fn recover(&mut self, e: crate::diag::Error, depth: u32) -> Res<()> {
        if self.errors.len() >= 19 {
            return Err(e);
        }
        self.errors.push(e);
        self.depth = depth;
        let mut braces = 0;
        while *self.tok() != Tok::Eof {
            if braces == 0 && self.at("}") {
                break;
            }
            let t = self.bump();
            match t {
                Tok::Sym("{") => braces += 1,
                Tok::Sym("}") => {
                    braces -= 1;
                    if braces == 0 {
                        break;
                    }
                }
                Tok::Sym(";") if braces == 0 => break,
                _ => {}
            }
        }
        Ok(())
    }

    fn params(&mut self) -> Res<Vec<(String, TypeExpr, Pos)>> {
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.at(")") {
            let pos = self.pos();
            let name = self.ident()?;
            self.expect(":")?;
            params.push((name, self.ty()?, pos));
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok(params)
    }

    fn func(&mut self, signature_ok: bool) -> Res<Func> {
        let pos = self.pos();
        self.expect("func")?;
        let name = self.ident()?;
        let mut generics = Vec::new();
        if self.eat("<") {
            loop {
                generics.push(self.ident()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(">")?;
        }
        let params = self.params()?;
        self.expect("->")?;
        let ret = self.ty()?;
        let body = if signature_ok && self.eat(";") { None } else { Some(self.block()?) };
        Ok(Func { name, generics, params, ret, body, export: false, is_static: false, is_override: false, is_private: false, pos })
    }

    fn enum_decl(&mut self, export: bool) -> Res<TypeDecl> {
        let pos = self.pos();
        self.expect("enum")?;
        let mut d = new_decl(Kind::Enum, self.ident()?, export, pos);
        self.expect("{")?;
        while !self.eat("}") {
            let vpos = self.pos();
            let name = self.ident()?;
            // `Add(Expr, Expr)`: data carried by this value.
            let mut payload = Vec::new();
            if self.eat("(") {
                while !self.at(")") {
                    payload.push(self.ty()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(")")?;
                if payload.is_empty() {
                    return err(vpos, "leave out the parentheses if a value carries nothing");
                }
            }
            d.payloads.push(payload);
            let mut value = None;
            if self.eat("=") {
                let negative = self.eat("-");
                let Tok::Int(n) = self.bump() else {
                    return err(vpos, "an enum value must be a whole number");
                };
                let n = if negative { -(n as i128) } else { n as i128 };
                let Ok(n) = i32::try_from(n) else {
                    return err(vpos, "enum value is out of range");
                };
                value = Some(n as i64);
            }
            d.values.push((name, value, vpos));
            if !self.eat(",") {
                self.expect("}")?;
                break;
            }
        }
        if d.values.is_empty() {
            return err(pos, "an enum needs at least one value");
        }
        Ok(d)
    }

    fn type_decl(&mut self, export: bool) -> Res<TypeDecl> {
        let pos = self.pos();
        let kind = match self.bump() {
            Tok::Keyword("class") => Kind::Class,
            Tok::Keyword("struct") => Kind::Struct,
            _ => Kind::Interface,
        };
        let mut d = new_decl(kind, self.ident()?, export, pos);
        if self.eat("<") {
            loop {
                d.generics.push(self.ident()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(">")?;
        }
        if self.eat("extends") {
            loop {
                d.extends.push(self.ty()?);
                if !self.eat(",") {
                    break;
                }
            }
        }
        self.expect("{")?;
        while !self.eat("}") {
            if *self.tok() == Tok::Eof {
                return err(self.pos(), "missing '}'");
            }
            let depth = self.depth;
            if let Err(e) = self.member(&mut d) {
                self.recover(e, depth)?;
            }
        }
        Ok(d)
    }

    fn member(&mut self, d: &mut TypeDecl) -> Res<()> {
        let pos = self.pos();
        let (mut export, mut is_static, mut is_override, mut is_private) = (false, false, false, false);
        loop {
            if self.eat("private") {
                is_private = true;
            } else if self.eat("export") {
                export = true;
            } else if self.eat("static") {
                is_static = true;
            } else if self.eat("override") {
                is_override = true;
            } else {
                break;
            }
        }
        let iface = d.kind == Kind::Interface;
        if is_private && (export || is_override || iface) {
            return err(pos, "'private' cannot be combined with 'export' or 'override', or used in an interface");
        }
        if iface && (is_static || !(self.at("func"))) {
            return err(pos, "an interface may only contain methods");
        }
        if is_static && is_override {
            return err(pos, "a static member cannot override");
        }
        if self.at("var") || self.at("const") {
            if is_override {
                return err(pos, "a field cannot override");
            }
            let mut v = self.var_decl(!is_static)?;
            v.export = export;
            v.is_static = is_static;
            v.is_private = is_private;
            d.fields.push(v);
        } else if self.at("func") {
            let mut f = self.func(iface)?;
            if !f.generics.is_empty() {
                return err(pos, "methods cannot be generic yet; use a generic function");
            }
            f.export = export || iface;
            f.is_static = is_static;
            f.is_override = is_override;
            f.is_private = is_private;
            d.methods.push(f);
        } else if self.eat("property") {
            let name = self.ident()?;
            self.expect(":")?;
            let ty = self.ty()?;
            self.expect("{")?;
            let mut any = false;
            while !self.eat("}") {
                let apos = self.pos();
                let which = self.ident()?;
                let (params, ret) = match which.as_str() {
                    "get" => (Vec::new(), ty.clone()),
                    "set" => {
                        let params = self.params()?;
                        if params.len() != 1 {
                            return err(apos, "'set' takes exactly one value");
                        }
                        let void = TypeExpr { name: "void".into(), args: vec![], suffix: vec![], pos: apos };
                        (params, void)
                    }
                    _ => return err(apos, "expected 'get' or 'set'"),
                };
                // The setter's value must have the property's type; checked later.
                let body = Some(self.block()?);
                let mut f = Func { name: format!("{which}.{name}"), generics: Vec::new(), params, ret, body, export, is_static, is_override, is_private, pos: apos };
                if which == "set" {
                    f.params.push((String::new(), ty.clone(), apos));
                }
                d.methods.push(f);
                any = true;
            }
            if !any {
                return err(pos, "a property needs 'get' or 'set'");
            }
        } else if self.eat("~") {
            if d.kind != Kind::Class || self.ident()? != d.name || d.dtor.is_some() {
                return err(pos, "a destructor is written '~ClassName()', once, in a class");
            }
            self.expect("(")?;
            self.expect(")")?;
            let body = Some(self.block()?);
            d.dtor = Some(plain_func("~", Vec::new(), body, pos));
        } else {
            if self.ident()? != d.name {
                return err(pos, "expected a field, method, property or constructor");
            }
            if is_static || is_override {
                return err(pos, "a constructor cannot be 'static' or 'override'");
            }
            let params = self.params()?;
            let body = Some(self.block()?);
            let mut f = plain_func("new", params, body, pos);
            f.export = export;
            f.is_private = is_private;
            d.ctors.push(f);
        }
        Ok(())
    }

    fn var_decl(&mut self, field: bool) -> Res<VarDecl> {
        let pos = self.pos();
        let is_const = self.bump() == Tok::Keyword("const");
        let name = self.ident()?;
        self.expect(":")?;
        let ty = self.ty()?;
        let init = if self.eat("=") { Some(self.expr()?) } else { None };
        // A constant field may instead be set by each constructor.
        if is_const && init.is_none() && !field {
            return err(pos, "a constant needs a value");
        }
        self.expect(";")?;
        Ok(VarDecl { name, ty, init, is_const, export: false, is_static: false, is_private: false, pos })
    }

    fn block(&mut self) -> Res<Vec<Stmt>> {
        self.enter()?;
        self.expect("{")?;
        let mut out = Vec::new();
        while !self.eat("}") {
            if *self.tok() == Tok::Eof {
                return err(self.pos(), "missing '}'");
            }
            let depth = self.depth;
            match self.stmt() {
                Ok(s) => out.push(s),
                Err(e) => self.recover(e, depth)?,
            }
        }
        self.depth -= 1;
        Ok(out)
    }

    fn if_stmt(&mut self) -> Res<Stmt> {
        self.enter()?;
        self.expect("if")?;
        let cond = self.expr()?;
        self.expect("then")?;
        let then = self.block()?;
        let other = if !self.eat("else") {
            Vec::new()
        } else if self.at("if") {
            vec![self.if_stmt()?]
        } else {
            self.block()?
        };
        self.depth -= 1;
        Ok(Stmt::If(cond, then, other))
    }

    fn stmt(&mut self) -> Res<Stmt> {
        let pos = self.pos();
        if self.at("var") || self.at("const") {
            return Ok(Stmt::Var(self.var_decl(false)?));
        }
        if self.at("if") {
            return self.if_stmt();
        }
        if self.at("{") {
            return Ok(Stmt::Block(self.block()?));
        }
        if self.eat("while") {
            let cond = self.expr()?;
            self.expect("then")?;
            return Ok(Stmt::While(cond, self.block()?));
        }
        if self.eat("do") {
            let body = self.block()?;
            self.expect("while")?;
            let cond = self.expr()?;
            self.expect(";")?;
            return Ok(Stmt::DoWhile(body, cond));
        }
        if self.eat("for") {
            let var = self.ident()?;
            self.expect(":")?;
            let ty = self.ty()?;
            self.expect("=")?;
            let start = self.expr()?;
            self.expect("to")?;
            let end = self.expr()?;
            let body = self.block()?;
            return Ok(Stmt::For { var, ty, start, end, body, pos });
        }
        if self.eat("foreach") {
            let var = self.ident()?;
            self.expect(":")?;
            let ty = self.ty()?;
            self.expect("in")?;
            let source = self.expr()?;
            let body = self.block()?;
            return Ok(Stmt::Foreach { var, ty, source, body, pos });
        }
        if self.eat("defer") {
            self.enter()?;
            let inner = self.stmt()?;
            self.depth -= 1;
            if !matches!(inner, Stmt::Expr(_) | Stmt::Block(_)) {
                return err(pos, "'defer' needs a call, an assignment or a block");
            }
            return Ok(Stmt::Defer(Box::new(inner), pos));
        }
        if self.eat("match") {
            return self.match_stmt(pos);
        }
        if self.eat("break") {
            self.expect(";")?;
            return Ok(Stmt::Break(pos));
        }
        if self.eat("continue") {
            self.expect(";")?;
            return Ok(Stmt::Continue(pos));
        }
        if self.eat("return") {
            let value = if self.at(";") { None } else { Some(self.expr()?) };
            self.expect(";")?;
            return Ok(Stmt::Return(value, pos));
        }
        let e = self.expr()?;
        // `x++;` and `x--;` are statements only.
        if self.at("++") || self.at("--") {
            let op = if self.bump() == Tok::Sym("++") { BinOp::Add } else { BinOp::Sub };
            assignable(&e)?;
            self.expect(";")?;
            let one = Box::new(mk(ExprKind::Int(1), pos));
            return Ok(Stmt::Expr(mk(ExprKind::Assign(Box::new(e), Some(op), one), pos)));
        }
        if !matches!(e.kind, ExprKind::Assign(..) | ExprKind::Call(..) | ExprKind::Apply(..) | ExprKind::GenericCall(..) | ExprKind::Method(..) | ExprKind::SuperMethod(..) | ExprKind::New(..)) {
            return err(pos, "this expression does nothing as a statement");
        }
        self.expect(";")?;
        Ok(Stmt::Expr(e))
    }

    fn match_stmt(&mut self, pos: Pos) -> Res<Stmt> {
        let subject = self.expr()?;
        self.expect("{")?;
        let mut cases = Vec::new();
        let mut default = None;
        while !self.eat("}") {
            if self.eat("case") {
                if default.is_some() {
                    return err(self.pos(), "'else' must be the last branch of a match");
                }
                let mut values = Vec::new();
                loop {
                    let mut value = self.expr()?;
                    let pos = self.pos();
                    // `case 1..5`, both ends included.
                    if self.eat("..") {
                        let end = self.expr()?;
                        value = mk(ExprKind::Range(value.into(), end.into()), pos);
                    }
                    values.push(value);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect("then")?;
                cases.push((values, self.block()?));
            } else if self.at("else") && default.is_none() {
                self.bump();
                self.expect("then")?;
                default = Some(self.block()?);
            } else {
                return err(self.pos(), "expected 'case', 'else' or '}'");
            }
        }
        Ok(Stmt::Match { subject, cases, default, pos })
    }

    pub fn expr(&mut self) -> Res<Expr> {
        self.enter()?;
        let e = self.assignment()?;
        self.depth -= 1;
        Ok(e)
    }

    fn assignment(&mut self) -> Res<Expr> {
        let lhs = self.conditional()?;
        let op = match self.tok() {
            Tok::Sym("=") => None,
            Tok::Sym("+=") => Some(BinOp::Add),
            Tok::Sym("-=") => Some(BinOp::Sub),
            Tok::Sym("*=") => Some(BinOp::Mul),
            Tok::Sym("&=") => Some(BinOp::BitAnd),
            Tok::Sym("|=") => Some(BinOp::BitOr),
            Tok::Sym("<<=") => Some(BinOp::Shl),
            _ if self.touching(">", ">=") => Some(BinOp::Shr),
            _ => return Ok(lhs),
        };
        let pos = self.pos();
        if self.touching(">", ">=") {
            self.bump();
        }
        self.bump();
        assignable(&lhs)?;
        let value = self.expr()?;
        Ok(mk(ExprKind::Assign(lhs.into(), op, value.into()), pos))
    }

    fn conditional(&mut self) -> Res<Expr> {
        let pos = self.pos();
        if !self.eat("if") {
            return self.or();
        }
        let c = self.expr()?;
        self.expect("then")?;
        let a = self.expr()?;
        self.expect("else")?;
        let b = self.expr()?;
        Ok(mk(ExprKind::Cond(c.into(), a.into(), b.into()), pos))
    }

    /// Left-associative chains also deepen the tree, so they count toward the limit.
    fn chain(
        &mut self,
        next: fn(&mut Self) -> Res<Expr>,
        pick: fn(&Tok) -> Option<fn(Box<Expr>, Box<Expr>) -> ExprKind>,
    ) -> Res<Expr> {
        let mut e = next(self)?;
        let start = self.depth;
        while let Some(build) = pick(self.tok()) {
            self.enter()?;
            let pos = self.pos();
            self.bump();
            let r = next(self)?;
            e = mk(build(e.into(), r.into()), pos);
        }
        self.depth = start;
        Ok(e)
    }

    fn or(&mut self) -> Res<Expr> {
        self.chain(Self::and, |t| match t {
            Tok::Keyword("or") => Some(ExprKind::Or),
            _ => None,
        })
    }

    fn and(&mut self) -> Res<Expr> {
        self.chain(Self::not, |t| match t {
            Tok::Keyword("and") => Some(ExprKind::And),
            _ => None,
        })
    }

    fn not(&mut self) -> Res<Expr> {
        let pos = self.pos();
        if !self.eat("not") {
            return self.comparison();
        }
        self.enter()?;
        let e = self.not()?;
        self.depth -= 1;
        Ok(mk(ExprKind::Not(e.into()), pos))
    }

    /// `is` and `as` are only special when they follow a value.
    fn type_test(&mut self) -> Res<Expr> {
        let e = self.bit_or()?;
        let pos = self.pos();
        let is = match self.tok() {
            Tok::Ident(w) if w == "is" => true,
            Tok::Ident(w) if w == "as" => false,
            _ => return Ok(e),
        };
        self.bump();
        let ty = self.ty()?;
        Ok(mk(if is { ExprKind::Is(e.into(), ty) } else { ExprKind::As(e.into(), ty) }, pos))
    }

    fn comparison(&mut self) -> Res<Expr> {
        let first = self.type_test()?;
        let pos = self.pos();
        let mut operands = vec![first];
        let mut ops = Vec::new();
        while let Tok::Sym(s @ ("==" | "<>" | "<" | ">" | "<=" | ">=")) = *self.tok() {
            // `>>=` is read as `>` `>=` and belongs to the assignment.
            if self.touching(">", ">=") {
                break;
            }
            self.bump();
            ops.push(s);
            operands.push(self.type_test()?);
        }
        if ops.is_empty() {
            Ok(operands.remove(0))
        } else {
            Ok(mk(ExprKind::Compare(operands, ops), pos))
        }
    }

    /// Two symbols with nothing between them. `>>` is read this way so that
    /// `Box<Box<int>>` still closes two type lists.
    fn touching(&self, a: &str, b: &str) -> bool {
        let (x, Some(y)) = (&self.toks[self.i], self.toks.get(self.i + 1)) else { return false };
        matches!(&x.tok, Tok::Sym(s) if *s == a)
            && matches!(&y.tok, Tok::Sym(s) if *s == b)
            && x.pos.line == y.pos.line
            && x.pos.col + a.len() as u32 == y.pos.col
    }

    // Bit operators bind tighter than comparisons, so `x & 1 == 1` means what it says.
    fn bit_or(&mut self) -> Res<Expr> {
        self.chain(Self::bit_xor, |t| match t {
            Tok::Sym("|") => Some(|a, b| ExprKind::Binary(BinOp::BitOr, a, b)),
            _ => None,
        })
    }

    fn bit_xor(&mut self) -> Res<Expr> {
        self.chain(Self::bit_and, |t| match t {
            Tok::Ident(w) if w == "xor" => Some(|a, b| ExprKind::Binary(BinOp::BitXor, a, b)),
            _ => None,
        })
    }

    fn bit_and(&mut self) -> Res<Expr> {
        self.chain(Self::shift, |t| match t {
            Tok::Sym("&") => Some(|a, b| ExprKind::Binary(BinOp::BitAnd, a, b)),
            _ => None,
        })
    }

    fn shift(&mut self) -> Res<Expr> {
        let mut e = self.additive()?;
        let start = self.depth;
        loop {
            let op = if self.at("<<") {
                BinOp::Shl
            } else if self.touching(">", ">") {
                BinOp::Shr
            } else {
                break;
            };
            self.enter()?;
            let pos = self.pos();
            self.bump();
            if op == BinOp::Shr {
                self.bump();
            }
            let r = self.additive()?;
            e = mk(ExprKind::Binary(op, e.into(), r.into()), pos);
        }
        self.depth = start;
        Ok(e)
    }

    fn additive(&mut self) -> Res<Expr> {
        self.chain(Self::term, |t| match t {
            Tok::Sym("+") => Some(|a, b| ExprKind::Binary(BinOp::Add, a, b)),
            Tok::Sym("-") => Some(|a, b| ExprKind::Binary(BinOp::Sub, a, b)),
            _ => None,
        })
    }

    fn term(&mut self) -> Res<Expr> {
        self.chain(Self::unary, |t| match t {
            Tok::Sym("*") => Some(|a, b| ExprKind::Binary(BinOp::Mul, a, b)),
            Tok::Sym("/") => Some(|a, b| ExprKind::Binary(BinOp::Div, a, b)),
            Tok::Sym("%") => Some(|a, b| ExprKind::Binary(BinOp::Rem, a, b)),
            _ => None,
        })
    }

    fn unary(&mut self) -> Res<Expr> {
        let pos = self.pos();
        let negate = self.at("-");
        if !negate && !self.at("~") {
            return self.power();
        }
        self.bump();
        self.enter()?;
        let e = self.unary()?;
        self.depth -= 1;
        Ok(mk(if negate { ExprKind::Neg(e.into()) } else { ExprKind::BitNot(e.into()) }, pos))
    }

    /// `^` binds tighter than unary minus and groups to the right.
    fn power(&mut self) -> Res<Expr> {
        let base = self.postfix()?;
        let pos = self.pos();
        if !self.eat("^") {
            return Ok(base);
        }
        self.enter()?;
        let exp = self.unary()?;
        self.depth -= 1;
        Ok(mk(ExprKind::Binary(BinOp::Pow, base.into(), exp.into()), pos))
    }

    /// Tries to read `<T, U>` followed by `(`; otherwise the `<` is a comparison.
    fn type_args(&mut self) -> Option<Vec<TypeExpr>> {
        let (start, depth) = (self.i, self.depth);
        self.bump();
        let mut types = Vec::new();
        while let Ok(t) = self.ty() {
            types.push(t);
            if !self.eat(",") {
                if self.eat(">") && self.at("(") {
                    return Some(types);
                }
                break;
            }
        }
        (self.i, self.depth) = (start, depth);
        None
    }

    fn args(&mut self) -> Res<Vec<Expr>> {
        self.expect("(")?;
        let mut args = Vec::new();
        while !self.at(")") {
            args.push(self.expr()?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok(args)
    }

    fn postfix(&mut self) -> Res<Expr> {
        let mut e = self.primary()?;
        let start = self.depth;
        while self.at(".") || self.at("[") || self.at("(") {
            self.enter()?;
            let pos = self.pos();
            if self.at("(") {
                let args = self.args()?;
                e = mk(ExprKind::Apply(e.into(), args), pos);
            } else if self.eat("[") {
                let index = self.expr()?;
                e = if self.eat("..") {
                    let end = self.expr()?;
                    mk(ExprKind::Slice(e.into(), index.into(), end.into()), pos)
                } else {
                    mk(ExprKind::Index(e.into(), index.into()), pos)
                };
                self.expect("]")?;
            } else {
                self.bump();
                // After a dot a keyword is just a name, as C uses words like `to`.
                let name = match self.tok() {
                    Tok::Keyword(k) => {
                        let k = k.to_string();
                        self.bump();
                        k
                    }
                    _ => self.ident()?,
                };
                let qualified = match &e.kind {
                    ExprKind::Name(ns) => Some(format!("{ns}.{name}")),
                    _ => None,
                };
                if let (Some(full), true) = (qualified, self.at("<")) {
                    if let Some(types) = self.type_args() {
                        let args = self.args()?;
                        e = mk(ExprKind::GenericCall(full, types, args), pos);
                        continue;
                    }
                }
                e = if self.at("(") {
                    let args = self.args()?;
                    mk(ExprKind::Method(e.into(), name, args), pos)
                } else {
                    mk(ExprKind::Field(e.into(), name), pos)
                };
            }
        }
        self.depth = start;
        Ok(e)
    }

    /// `[a, b]`, `["k": v]`, `[]` or `[:]`.
    fn collection(&mut self, pos: Pos) -> Res<Expr> {
        if self.eat(":") {
            self.expect("]")?;
            return Ok(mk(ExprKind::Map(Vec::new()), pos));
        }
        let mut list = Vec::new();
        let mut map = Vec::new();
        while !self.at("]") {
            let first = self.expr()?;
            if self.eat(":") {
                map.push((first, self.expr()?));
            } else {
                list.push(first);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect("]")?;
        match (list.is_empty(), map.is_empty()) {
            (_, true) => Ok(mk(ExprKind::List(list), pos)),
            (true, false) => Ok(mk(ExprKind::Map(map), pos)),
            _ => err(pos, "cannot mix list items and 'key: value' pairs"),
        }
    }

    fn primary(&mut self) -> Res<Expr> {
        let pos = self.pos();
        let kind = match self.bump() {
            Tok::Int(v) => ExprKind::Int(v),
            Tok::Float(v) => ExprKind::Float(v),
            Tok::Str(s) => ExprKind::Str(s),
            Tok::Interp(pieces) => {
                let mut parts = Vec::new();
                for piece in pieces {
                    match piece {
                        Piece::Text(t) => parts.push((None, t)),
                        Piece::Code(tokens, spec) => {
                            let mut inner = Parser::new(tokens);
                            inner.depth = self.depth;
                            let e = inner.expr()?;
                            if *inner.tok() != Tok::Eof {
                                return err(inner.pos(), format!("expected '}}', found {}", describe(inner.tok())));
                            }
                            parts.push((Some(e), spec));
                        }
                    }
                }
                ExprKind::Interp(parts)
            }
            Tok::Char(c) => ExprKind::Char(c),
            Tok::Keyword("true") => ExprKind::Bool(true),
            Tok::Keyword("false") => ExprKind::Bool(false),
            Tok::Keyword("null") => ExprKind::Null,
            Tok::Keyword("func") => {
                let params = self.params()?;
                self.expect("->")?;
                let ret = self.ty()?;
                ExprKind::Lambda(params, ret, self.block()?)
            }
            Tok::Keyword("self") => ExprKind::SelfRef,
            Tok::Keyword(k @ ("this" | "super")) if self.at("(") => ExprKind::Call(k.into(), self.args()?),
            Tok::Keyword("super") => {
                self.expect(".")?;
                let name = self.ident()?;
                ExprKind::SuperMethod(name, self.args()?)
            }
            Tok::Keyword("new") => {
                let ty = self.ty()?;
                ExprKind::New(ty, self.args()?)
            }
            Tok::Ident(name) if self.at("(") => ExprKind::Call(name, self.args()?),
            Tok::Ident(name) if self.at("<") => match self.type_args() {
                Some(types) => ExprKind::GenericCall(name, types, self.args()?),
                None => ExprKind::Name(name),
            },
            Tok::Ident(name) => ExprKind::Name(name),
            Tok::Sym("(") => {
                let e = self.expr()?;
                self.expect(")")?;
                return Ok(e);
            }
            Tok::Sym("[") => return self.collection(pos),
            t => return err(pos, format!("expected an expression, found {}", describe(&t))),
        };
        Ok(mk(kind, pos))
    }
}

fn assignable(e: &Expr) -> Res<()> {
    match e.kind {
        ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..) => Ok(()),
        _ => err(e.pos, "this cannot be assigned to"),
    }
}

fn plain_func(name: &str, params: Vec<(String, TypeExpr, Pos)>, body: Option<Vec<Stmt>>, pos: Pos) -> Func {
    let ret = TypeExpr { name: "void".into(), args: vec![], suffix: vec![], pos };
    Func { name: name.into(), generics: Vec::new(), params, ret, body, export: false, is_static: false, is_override: false, is_private: false, pos }
}

fn new_decl(kind: Kind, name: String, export: bool, pos: Pos) -> TypeDecl {
    TypeDecl {
        kind,
        name,
        generics: Vec::new(),
        extends: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        ctors: Vec::new(),
        dtor: None,
        values: Vec::new(),
        payloads: Vec::new(),
        export,
        pos,
    }
}

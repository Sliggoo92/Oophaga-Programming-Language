//! The built-in library: strings, arrays, input, files and a few helpers.

use super::expr::op;
use super::*;
use crate::ast::Kind;

impl<'a> Checker<'a> {
    fn exactly(&mut self, name: &str, args: &[ast::Expr], types: &[Ty], ctx: &mut Ctx, pos: Pos) -> Res<Vec<Expr>> {
        if args.len() != types.len() {
            return err(pos, format!("'{name}' takes {} argument(s)", types.len()));
        }
        args.iter().zip(types).map(|(a, &t)| self.require(a, t, ctx)).collect()
    }

    /// An optional that is empty when the C call `test` fails.
    fn maybe(&mut self, inner: Ty, declare: &str, test: &str, args: Vec<Expr>, pos: Pos) -> Res<Expr> {
        let t = self.opt(inner, pos)?;
        let code = format!("({{ {declare}; T{t} oo_r = {{.has = 0}}; if ({test}) {{ oo_r.has = 1; oo_r.v = oo_v; }} oo_r; }})");
        Ok(op(t, code, args))
    }

    /// A `Result` built from a C call that returns an error message or null.
    fn fallible(&mut self, value: Ty, run: &str, args: Vec<Expr>) -> Expr {
        let n = self.builtin_errors[0];
        let error = self.noms[n].ty;
        let t = self.t.intern(TK::Result(value, error));
        let declare = if value == VOID { String::new() } else { format!("@T{value}; oo_v = @default{value};") };
        let keep = if value == VOID { "" } else { "oo_r.v = oo_v;" };
        let code = format!(
            "({{ {declare} const char *oo_m = {run}; T{t} oo_r = {{.ok = 0}}; \
             if (oo_m) {{ oo_r.e = new{n}(); ctor_builtin{n}(oo_r.e, oo_m); }} \
             else {{ oo_r.ok = 1; {keep} }} oo_r; }})"
        );
        op(t, code, args)
    }

    /// Free functions that are built in. A user's own function of the same name wins.
    pub fn library_call(&mut self, name: &str, args: &[ast::Expr], ctx: &mut Ctx, pos: Pos) -> Res<Option<Expr>> {
        let at = pos.at();
        Ok(Some(match name {
            "spawn" => {
                if args.len() != 2 {
                    return err(pos, "'spawn' takes a function and a string");
                }
                let entry = match &args[0].kind {
                    ast::ExprKind::Name(n) => {
                        let full = self.qualify(&self.funcs, n, ctx.file);
                        let found = self.funcs.get(&full).and_then(|l| l.iter().find(|(m, _)| m.params == [STR] && m.ret == STR)).cloned();
                        match found {
                            Some((m, file)) => {
                                self.visible(file, m.export, ctx.file, &full, pos)?;
                                Some(m.cname)
                            }
                            None => None,
                        }
                    }
                    _ => None,
                };
                let Some(entry) = entry else {
                    return err(pos, "a thread starts in a named function 'func(input: string) -> string'");
                };
                let input = self.require(&args[1], STR, ctx)?;
                op(INT, format!("oo_thread_spawn({entry}, {{0}}, {at})"), vec![input])
            }
            "waitFor" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                op(STR, format!("oo_thread_wait({{0}}, {at})"), a)
            }
            "channel" => {
                self.exactly(name, args, &[], ctx, pos)?;
                op(INT, format!("oo_chan_new({at})"), vec![])
            }
            "send" => {
                let a = self.exactly(name, args, &[INT, STR], ctx, pos)?;
                op(BOOL, format!("oo_chan_send({{0}}, {{1}}, {at})"), a)
            }
            "receive" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                self.maybe(STR, &format!("const char *oo_v = oo_chan_receive({{0}}, {at})"), "oo_v", a, pos)?
            }
            "closeChannel" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                op(VOID, format!("oo_chan_close({{0}}, {at})"), a)
            }
            "netListen" | "netConnect" => {
                let a = self.exactly(name, args, &[STR, INT], ctx, pos)?;
                let server = name == "netListen";
                self.fallible(INT, &format!("oo_net_open({{0}}, {{1}}, {server}, &oo_v)"), a)
            }
            "netAccept" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                self.fallible(INT, "oo_net_accept({0}, &oo_v)", a)
            }
            "netPort" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                op(INT, "oo_net_port({0})", a)
            }
            "netSend" => {
                let a = self.exactly(name, args, &[INT, STR], ctx, pos)?;
                self.fallible(VOID, "oo_net_send({0}, {1})", a)
            }
            "netReceive" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                self.fallible(STR, "oo_net_receive({0}, &oo_v)", a)
            }
            "netClose" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                op(VOID, "oo_net_close({0})", a)
            }
            "readLine" => {
                self.exactly(name, args, &[], ctx, pos)?;
                self.maybe(STR, "const char *oo_v = oo_read_line()", "oo_v", vec![], pos)?
            }
            "readFile" => {
                let a = self.exactly(name, args, &[STR], ctx, pos)?;
                self.fallible(STR, "oo_read_file({0}, &oo_v)", a)
            }
            "writeFile" | "appendFile" => {
                let a = self.exactly(name, args, &[STR, STR], ctx, pos)?;
                let mode = if name == "writeFile" { "wb" } else { "ab" };
                self.fallible(VOID, &format!("oo_write_file({{0}}, {{1}}, \"{mode}\")"), a)
            }
            "deleteFile" => {
                let a = self.exactly(name, args, &[STR], ctx, pos)?;
                self.fallible(VOID, "oo_delete_file({0})", a)
            }
            "fileExists" => {
                let a = self.exactly(name, args, &[STR], ctx, pos)?;
                op(BOOL, "oo_file_exists({0})", a)
            }
            "args" => {
                self.exactly(name, args, &[], ctx, pos)?;
                let t = self.t.intern(TK::Array(STR, None));
                op(t, "oo_args()", vec![])
            }
            "random" => {
                let a = self.exactly(name, args, &[INT, INT], ctx, pos)?;
                op(INT, format!("oo_random({{0}}, {{1}}, {at})"), a)
            }
            "randomSeed" => {
                let a = self.exactly(name, args, &[INT], ctx, pos)?;
                op(VOID, "oo_random_seed((uint64_t){0})", a)
            }
            "clockMillis" => {
                self.exactly(name, args, &[], ctx, pos)?;
                let int64 = PRIMITIVES.iter().find(|p| p.0 == "int64").expect("listed").1;
                op(int64, "oo_clock_millis()", vec![])
            }
            _ => return Ok(None),
        }))
    }

    /// Methods on strings, arrays and printable values.
    pub fn library_method(&mut self, me: Expr, name: &str, args: &[ast::Expr], ctx: &mut Ctx, pos: Pos) -> Res<Option<Expr>> {
        let ty = me.ty;
        let at = pos.at();
        let kind = self.t.kind(ty).clone();
        let is_enum = matches!(kind, TK::Nom(n) if self.noms[n].kind == Kind::Enum);

        if name == "toString" && (self.t.is_numeric(ty) || matches!(ty, BOOL | CHAR | STR) || is_enum) {
            self.exactly(name, args, &[], ctx, pos)?;
            let code = match kind {
                TK::Nom(n) if !self.noms[n].payloads.is_empty() => format!("oo_enum{n}(((oo_obj *)oo_nn({{0}}, {at}))->id)"),
                TK::Nom(n) => format!("oo_enum{n}({{0}})"),
                TK::Int { signed: true, .. } => "oo_str_i64({0})".into(),
                TK::Int { .. } => "oo_str_u64({0})".into(),
                _ if ty == STR => "{0}".into(),
                _ => format!("oo_str_{}({{0}})", self.tag(ty)),
            };
            return Ok(Some(op(STR, code, vec![me])));
        }

        if ty == STR {
            let strings = self.t.intern(TK::Array(STR, None));
            let int64 = PRIMITIVES.iter().find(|p| p.0 == "int64").expect("listed").1;
            let simple = |ret: Ty, f: &str, n: usize| (ret, f.to_string(), n);
            let found = match name {
                "contains" => Some(simple(BOOL, "oo_contains({0}, {1})", 1)),
                "startsWith" => Some(simple(BOOL, "oo_starts({0}, {1})", 1)),
                "endsWith" => Some(simple(BOOL, "oo_ends({0}, {1})", 1)),
                "trim" => Some(simple(STR, "oo_trim({0})", 0)),
                "toUpper" => Some(simple(STR, "oo_recase({0}, true)", 0)),
                "toLower" => Some(simple(STR, "oo_recase({0}, false)", 0)),
                "replace" => Some(simple(STR, "oo_replace({0}, {1}, {2})", 2)),
                "split" => Some((strings, format!("oo_split({{0}}, {{1}}, {at})"), 1)),
                _ => None,
            };
            if let Some((ret, code, count)) = found {
                let mut all = vec![me];
                all.extend(self.exactly(name, args, &vec![STR; count], ctx, pos)?);
                return Ok(Some(op(ret, code, all)));
            }
            return Ok(match name {
                "indexOf" => {
                    let mut all = vec![me];
                    all.extend(self.exactly(name, args, &[STR], ctx, pos)?);
                    Some(self.maybe(INT, "int32_t oo_v = oo_index_of({0}, {1})", "oo_v >= 0", all, pos)?)
                }
                "parseInt" => {
                    self.exactly(name, args, &[], ctx, pos)?;
                    let test = "oo_parse_i64({0}, &oo_w) && oo_w >= INT32_MIN && oo_w <= INT32_MAX && (oo_v = (int32_t)oo_w, true)";
                    Some(self.maybe(INT, "int64_t oo_w = 0; int32_t oo_v = 0", test, vec![me], pos)?)
                }
                "parseInt64" => {
                    self.exactly(name, args, &[], ctx, pos)?;
                    Some(self.maybe(int64, "int64_t oo_v = 0", "oo_parse_i64({0}, &oo_v)", vec![me], pos)?)
                }
                "parseDecimal" => {
                    self.exactly(name, args, &[], ctx, pos)?;
                    Some(self.maybe(DECIMAL, "int64_t oo_v = 0", "oo_parse_dec({0}, &oo_v)", vec![me], pos)?)
                }
                "parseDouble" => {
                    self.exactly(name, args, &[], ctx, pos)?;
                    Some(self.maybe(DOUBLE, "double oo_v = 0", "oo_parse_f64({0}, &oo_v)", vec![me], pos)?)
                }
                _ => None,
            });
        }

        if let TK::Array(el, _) = kind {
            let sortable = self.t.is_numeric(el) || matches!(el, CHAR | STR);
            let equatable = sortable || el == BOOL || matches!(self.t.kind(el), TK::Nom(n) if self.noms[*n].kind != Kind::Struct && self.noms[*n].payloads.is_empty());
            return Ok(match name {
                "contains" | "indexOf" if equatable => {
                    let mut all = vec![me];
                    all.extend(self.exactly(name, args, &[el], ctx, pos)?);
                    let same = if el == STR { "!oo_strcmp(oo_p[oo_i], {1})" } else { "oo_p[oo_i] == {1}" };
                    let search = format!(
                        "int32_t oo_v = -1; {{ oo_array *oo_a = oo_nn({{0}}, {at}); @T{el};*oo_p = (@T{el};*)oo_a->data; \
                         for (int64_t oo_i = 0; oo_i < oo_a->len; oo_i++) if ({same}) {{ oo_v = (int32_t)oo_i; break; }} }}"
                    );
                    Some(if name == "contains" {
                        op(BOOL, format!("({{ {search} oo_v >= 0; }})"), all)
                    } else {
                        self.maybe(INT, &search, "oo_v >= 0", all, pos)?
                    })
                }
                "sort" if sortable => {
                    self.exactly(name, args, &[], ctx, pos)?;
                    Some(op(VOID, format!("oo_sort_{}({{0}}, {at})", self.tag(el)), vec![me]))
                }
                "map" | "filter" => {
                    if args.len() != 1 {
                        return err(pos, format!("'{name}' takes a function"));
                    }
                    let f = self.check(&args[0], None, ctx)?;
                    let result = match self.t.kind(f.ty) {
                        TK::Fn(p, r) if *p == [el] && (if name == "filter" { *r == BOOL } else { *r != VOID }) => *r,
                        _ => return err(pos, format!("'{name}' needs a function taking '{}'", self.show(el))),
                    };
                    let out = if name == "map" { result } else { el };
                    let t = self.t.intern(TK::Array(out, None));
                    let keep = if name == "map" {
                        format!("@T{out}; oo_y = oo_f(oo_fn, oo_x); *(@T{out};*)oo_array_push(oo_r, {at}) = oo_y;")
                    } else {
                        format!("if (oo_f(oo_fn, oo_x)) *(@T{out};*)oo_array_push(oo_r, {at}) = oo_x;")
                    };
                    let code = format!(
                        "({{ oo_array *oo_a = oo_nn({{0}}, {at}); void *oo_fn = oo_nn({{1}}, {at}); \
                         @T{result};(*oo_f)(void *, @T{el};) = *(void **)oo_fn; \
                         oo_array *oo_r = oo_array_new(sizeof(@T{out};), 0, false); \
                         for (int64_t oo_i = 0; oo_i < oo_a->len; oo_i++) {{ @T{el}; oo_x = ((@T{el};*)oo_a->data)[oo_i]; {keep} }} oo_r; }})"
                    );
                    Some(op(t, code, vec![me, f]))
                }
                "reverse" => {
                    self.exactly(name, args, &[], ctx, pos)?;
                    Some(op(VOID, format!("oo_array_reverse({{0}}, {at})"), vec![me]))
                }
                "join" if el == STR => {
                    let mut all = vec![me];
                    all.extend(self.exactly(name, args, &[STR], ctx, pos)?);
                    Some(op(STR, format!("oo_join({{0}}, {{1}}, {at})"), all))
                }
                _ => None,
            });
        }

        if self.t.is_numeric(ty) && matches!(name, "min" | "max") {
            let mut all = vec![me];
            all.extend(self.exactly(name, args, &[ty], ctx, pos)?);
            let cmp = if name == "min" { "<" } else { ">" };
            return Ok(Some(op(ty, format!("({{1}} {cmp} {{0}} ? {{1}} : {{0}})"), all)));
        }
        Ok(None)
    }
}

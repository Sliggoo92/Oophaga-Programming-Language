//! Typed, lowered program: what the checker hands to the code generator.

use std::collections::HashMap;

pub type Ty = usize;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TK {
    Void,
    Bool,
    Char,
    Str,
    Int { bits: u8, signed: bool, native: bool },
    Float,
    Double,
    Decimal,
    Null,
    /// A class, struct, interface or enum instance.
    Nom(usize),
    Array(Ty, Option<u64>),
    Dict(Ty, Ty),
    Opt(Ty),
    Result(Ty, Ty),
    /// An opaque address from C.
    Pointer,
    Fn(Vec<Ty>, Ty),
}

pub const VOID: Ty = 0;
pub const BOOL: Ty = 1;
pub const CHAR: Ty = 2;
pub const STR: Ty = 3;
pub const INT: Ty = 4;
pub const FLOAT: Ty = 5;
pub const DOUBLE: Ty = 6;
pub const DECIMAL: Ty = 7;
pub const POINTER: Ty = 18;

pub const PRIMITIVES: &[(&str, Ty)] = &[
    ("void", VOID), ("bool", BOOL), ("char", CHAR), ("string", STR), ("int", INT),
    ("float", FLOAT), ("double", DOUBLE), ("decimal", DECIMAL),
    ("uint", 9), ("int8", 10), ("int16", 11), ("int32", 12), ("int64", 13),
    ("uint8", 14), ("uint16", 15), ("uint32", 16), ("uint64", 17), ("pointer", POINTER),
];

pub struct Types {
    pub list: Vec<TK>,
    map: HashMap<TK, Ty>,
}

impl Types {
    pub fn new() -> Types {
        let mut t = Types { list: Vec::new(), map: HashMap::new() };
        let int = |bits, signed, native| TK::Int { bits, signed, native };
        for k in [
            TK::Void, TK::Bool, TK::Char, TK::Str, int(32, true, true), TK::Float, TK::Double,
            TK::Decimal, TK::Null,
        ] {
            t.intern(k);
        }
        // Ids 9.. match the order in PRIMITIVES.
        t.intern(int(32, false, true));
        for signed in [true, false] {
            for bits in [8, 16, 32, 64] {
                t.intern(int(bits, signed, false));
            }
        }
        t.intern(TK::Pointer);
        t
    }
    pub fn intern(&mut self, k: TK) -> Ty {
        if let Some(&id) = self.map.get(&k) {
            return id;
        }
        self.list.push(k.clone());
        self.map.insert(k, self.list.len() - 1);
        self.list.len() - 1
    }
    pub fn kind(&self, t: Ty) -> &TK {
        &self.list[t]
    }
    pub fn is_int(&self, t: Ty) -> bool {
        matches!(self.list[t], TK::Int { .. })
    }
    pub fn is_real(&self, t: Ty) -> bool {
        t == FLOAT || t == DOUBLE
    }
    pub fn is_numeric(&self, t: Ty) -> bool {
        self.is_int(t) || self.is_real(t) || t == DECIMAL
    }
    pub fn int_range(&self, t: Ty) -> Option<(i128, i128)> {
        match self.list[t] {
            TK::Int { bits, signed: true, .. } => Some((-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)),
            TK::Int { bits, signed: false, .. } => Some((0, (1i128 << bits) - 1)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub ty: Ty,
    pub kind: E,
}

#[derive(Debug, Clone)]
pub enum E {
    /// A C expression with no side effects that needs no temporary.
    Lit(String),
    Load(Box<Place>),
    /// Address of a place, for calling struct methods.
    Addr(Box<Place>),
    /// A C template; `{0}`, `{1}` are replaced by the evaluated arguments.
    Op(String, Vec<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Operands and, for each step, a C template comparing `{0}` with `{1}`.
    Chain(Vec<Expr>, Vec<String>),
    /// `op` combines the old value `{0}` with the new one `{1}`.
    Assign { place: Box<Place>, op: Option<String>, value: Box<Expr> },
    SetProp { object: Box<Expr>, get: Option<String>, set: String, op: Option<String>, value: Box<Expr> },
    /// A function value: the code and the values it captured.
    Closure(String, Vec<Expr>),
    /// Call of a function value.
    Apply(Box<Expr>, Vec<Expr>),
    /// A new value of an enum that carries data.
    Variant { nom: usize, tag: usize, args: Vec<Expr> },
    /// Array literal.
    List(Vec<Expr>),
    /// Dictionary literal.
    Map(Vec<(Expr, Expr)>),
    /// Allocate with `alloc`, run `ctor` on it, give back the object.
    New { alloc: String, ctor: String, by_value: bool, args: Vec<Expr> },
}

#[derive(Debug, Clone)]
pub enum Place {
    Var(String),
    /// Field of a class object held by a reference.
    ObjField(Expr, usize, String),
    /// Field of a struct that is itself a place.
    Field(Box<Place>, String),
    /// The struct a pointer refers to (`self` in struct methods).
    Deref(String, Ty),
    Index(Expr, Expr, u32),
    Entry { dict: Expr, key: Expr, insert: bool, line: u32 },
    /// A value copied into a temporary so that it has an address.
    Temp(Expr),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let(String, Ty, Option<Expr>),
    Expr(Expr),
    Block(Vec<Stmt>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    /// `head` runs before each pass, `tail` after it and after `continue`.
    Loop { head: Vec<Stmt>, body: Vec<Stmt>, tail: Vec<Stmt>, forever: bool },
    /// Leaves a loop from its head or tail; never written by users.
    ExitIf(Expr),
    Break,
    Continue,
    Return(Option<Expr>),
    Defer(Box<Stmt>),
    /// The source position of the statement that follows, for debuggers.
    Line(u32),
}

pub struct Func {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub body: Vec<Stmt>,
}

pub struct StructDef {
    pub nom: usize,
    pub is_class: bool,
    pub fields: Vec<(String, Ty)>,
    /// Constructor to run for a struct's default value.
    pub zero_ctor: Option<String>,
}

pub struct Dispatch {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub cases: Vec<(usize, String)>,
}

pub struct Extern {
    pub name: String,
    pub symbol: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

pub struct Tagged {
    pub nom: usize,
    pub names: Vec<String>,
    pub payloads: Vec<Vec<Ty>>,
}

pub struct Program {
    pub types: Types,
    /// Functions handed to C: (function value's code, parameters, result).
    pub callbacks: Vec<(String, Vec<Ty>, Ty)>,
    pub tagged: Vec<Tagged>,
    /// For each type tested with `is` or `as`: the class ids that pass.
    pub type_tests: Vec<(usize, Vec<usize>)>,
    pub externs: Vec<Extern>,
    /// For each lambda or function value, the types it captures.
    pub closures: Vec<(String, Vec<Ty>)>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<(usize, Vec<(String, i64)>)>,
    pub globals: Vec<(String, Ty)>,
    pub init: Vec<Stmt>,
    pub funcs: Vec<Func>,
    pub dispatch: Vec<Dispatch>,
    /// (class id, destructors to run, most derived first)
    pub dtors: Vec<(usize, Vec<String>)>,
    pub files: Vec<String>,
    pub main: (String, bool),
}

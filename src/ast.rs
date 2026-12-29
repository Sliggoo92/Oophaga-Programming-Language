//! Syntax tree, as written in the source.

use crate::diag::Pos;

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub name: String,
    pub args: Vec<TypeExpr>,
    pub suffix: Vec<Suffix>,
    pub pos: Pos,
}

#[derive(Debug, Clone, Copy)]
pub enum Suffix {
    Array(Option<u64>),
    Optional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

impl BinOp {
    pub fn is_bits(self) -> bool {
        matches!(self, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr)
    }
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Pow => "^",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "xor",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            BinOp::Add => "add",
            BinOp::Sub => "sub",
            BinOp::Mul => "mul",
            BinOp::Div => "div",
            BinOp::Rem => "rem",
            BinOp::Pow => "pow",
            BinOp::BitAnd => "and",
            BinOp::BitOr => "or",
            BinOp::BitXor => "xor",
            BinOp::Shl => "shl",
            BinOp::Shr => "shr",
        }
    }
}

#[derive(Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub pos: Pos,
}

#[derive(Debug)]
pub enum ExprKind {
    Int(u64),
    Float(String),
    Str(String),
    Char(char),
    Bool(bool),
    Null,
    SelfRef,
    Name(String),
    Field(Box<Expr>, String),
    Method(Box<Expr>, String, Vec<Expr>),
    SuperMethod(String, Vec<Expr>),
    Call(String, Vec<Expr>),
    Lambda(Vec<(String, TypeExpr, Pos)>, TypeExpr, Vec<Stmt>),
    /// Calling a function value: `handlers[0](x)`
    Apply(Box<Expr>, Vec<Expr>),
    /// `x is T`
    Is(Box<Expr>, TypeExpr),
    /// `x as T`, giving `T?`
    As(Box<Expr>, TypeExpr),
    /// `~x`
    BitNot(Box<Expr>),
    /// `lo..hi` in a `case`.
    Range(Box<Expr>, Box<Expr>),
    /// `$"..."`: text, or a value with its format.
    Interp(Vec<(Option<Expr>, String)>),
    /// `name<T>(...)`
    GenericCall(String, Vec<TypeExpr>, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Box<Expr>, Box<Expr>),
    New(TypeExpr, Vec<Expr>),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    /// `a < b <= c`: operands and the operators between them.
    Compare(Vec<Expr>, Vec<&'static str>),
    Assign(Box<Expr>, Option<BinOp>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
}

#[derive(Debug)]
pub struct VarDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub init: Option<Expr>,
    pub is_const: bool,
    pub export: bool,
    pub is_static: bool,
    pub is_private: bool,
    pub pos: Pos,
}

#[derive(Debug)]
pub enum Stmt {
    Var(VarDecl),
    Expr(Expr),
    Block(Vec<Stmt>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    DoWhile(Vec<Stmt>, Expr),
    For { var: String, ty: TypeExpr, start: Expr, end: Expr, body: Vec<Stmt>, pos: Pos },
    Foreach { var: String, ty: TypeExpr, source: Expr, body: Vec<Stmt>, pos: Pos },
    Match { subject: Expr, cases: Vec<(Vec<Expr>, Vec<Stmt>)>, default: Option<Vec<Stmt>>, pos: Pos },
    Break(Pos),
    Continue(Pos),
    Return(Option<Expr>, Pos),
    Defer(Box<Stmt>, Pos),
}

#[derive(Debug)]
pub struct Func {
    pub name: String,
    pub generics: Vec<String>,
    pub params: Vec<(String, TypeExpr, Pos)>,
    pub ret: TypeExpr,
    /// Missing for an interface method with no default.
    pub body: Option<Vec<Stmt>>,
    pub export: bool,
    pub is_static: bool,
    pub is_override: bool,
    /// Hidden even from the rest of its file.
    pub is_private: bool,
    pub pos: Pos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Class,
    Struct,
    Interface,
    Enum,
}

#[derive(Debug)]
pub struct TypeDecl {
    pub kind: Kind,
    pub name: String,
    pub generics: Vec<String>,
    pub extends: Vec<TypeExpr>,
    pub fields: Vec<VarDecl>,
    /// Properties appear here as methods named `get.x` and `set.x`.
    pub methods: Vec<Func>,
    pub ctors: Vec<Func>,
    pub dtor: Option<Func>,
    pub values: Vec<(String, Option<i64>, Pos)>,
    /// What each enum value carries, in the same order.
    pub payloads: Vec<Vec<TypeExpr>>,
    pub export: bool,
    pub pos: Pos,
}

#[derive(Debug, Default)]
pub struct Program {
    pub types: Vec<TypeDecl>,
    pub globals: Vec<VarDecl>,
    pub funcs: Vec<Func>,
    /// For each file, the files it imports directly.
    pub imports: Vec<Vec<u32>>,
    /// For each file, names given by `import ... as name;` to Oophaga files,
    /// mapped to that file's namespace.
    pub renames: Vec<std::collections::HashMap<String, String>>,
    /// Other names for imported C structs.
    pub type_aliases: std::collections::HashMap<String, String>,
    /// Why a `header.name` a program mentions cannot be used.
    pub c_problems: std::collections::HashMap<String, String>,
    /// For each file, its namespace (empty if none).
    pub namespaces: Vec<String>,
    /// C functions declared with `extern func`.
    pub externs: Vec<Func>,
    /// Libraries and C files named by `extern link` and `extern source`.
    pub links: Vec<String>,
    pub sources: Vec<String>,
}

/// `import "path";` or `import "path" as name;`
#[derive(Debug)]
pub struct Import {
    pub path: String,
    pub alias: Option<String>,
    pub pos: Pos,
}

//! Typed intermediate representation.
//!
//! The IR is the only thing codegen sees. Every node keeps the id of the Blockly
//! block it came from. It is deliberately structured (no gotos), so codegen maps
//! it straight onto wasm blocks and loops.
//!
//! Growth path: M3 adds more `Ty` variants (string, list, record, variant, ...) whose
//! canonical-ABI lowering/lifting lives in codegen; async adds suspending calls
//! (a flag on [`Call`] / [`FuncDecl`]).

/// Value types. Only flat primitives for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Bool,
    S32,
    S64,
    U32,
    U64,
    F32,
    F64,
}

impl Ty {
    pub fn from_wit_name(name: &str) -> Option<Ty> {
        Some(match name {
            "bool" => Ty::Bool,
            "s32" => Ty::S32,
            "s64" => Ty::S64,
            "u32" => Ty::U32,
            "u64" => Ty::U64,
            "f32" => Ty::F32,
            "f64" => Ty::F64,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Ty::Bool => "bool",
            Ty::S32 => "s32",
            Ty::S64 => "s64",
            Ty::U32 => "u32",
            Ty::U64 => "u64",
            Ty::F32 => "f32",
            Ty::F64 => "f64",
        }
    }

    pub fn is_numeric(self) -> bool {
        self != Ty::Bool
    }

    pub fn is_float(self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Ty::S32 | Ty::S64)
    }
}

/// A function signature, taken from the WIT world.
#[derive(Debug, Clone, PartialEq)]
pub struct Signature {
    pub params: Vec<(String, Ty)>,
    pub result: Option<Ty>,
}

/// A function of the world: an export to implement or an import to call.
#[derive(Debug, Clone, PartialEq)]
pub struct FuncDecl {
    /// Qualified interface name (`ns:pkg/iface@ver`), `None` for world-level functions.
    pub iface: Option<String>,
    pub name: String,
    /// `Err` holds the reason the function uses features we cannot compile yet.
    pub sig: Result<Signature, String>,
}

impl FuncDecl {
    /// `name` for world-level functions, else `iface#name`. This is the export key of
    /// the project format, the import key of the analysis, and (legacy mangling) the
    /// core wasm export name.
    pub fn key(&self) -> String {
        match &self.iface {
            Some(i) => format!("{i}#{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// A function body ready for codegen.
#[derive(Debug)]
pub struct Function {
    /// Export key, see [`FuncDecl::key`].
    pub key: String,
    pub sig: Signature,
    /// Types of the locals (variables); local `i` is [`LocalId`]`(i)`.
    /// Parameters are addressed separately via [`ExprKind::Param`].
    pub locals: Vec<Ty>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalId(pub u32);

#[derive(Debug)]
pub struct Stmt {
    pub block_id: String,
    pub kind: StmtKind,
}

#[derive(Debug)]
pub enum StmtKind {
    Set(LocalId, Expr),
    Return(Option<Expr>),
    If {
        cond: Expr,
        then: Vec<Stmt>,
        otherwise: Vec<Stmt>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    /// A call evaluated for its effects (only result-less calls so far).
    Expr(Call),
}

/// Call of an imported function.
#[derive(Debug)]
pub struct Call {
    /// Index into the world's import list.
    pub import: usize,
    pub args: Vec<Expr>,
}

#[derive(Debug)]
pub struct Expr {
    pub block_id: String,
    pub ty: Ty,
    pub kind: ExprKind,
}

#[derive(Debug)]
pub enum ExprKind {
    Const(Const),
    Param(u32),
    Local(LocalId),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Compare(CmpOp, Box<Expr>, Box<Expr>),
    /// Short-circuiting `&&`.
    And(Box<Expr>, Box<Expr>),
    /// Short-circuiting `||`.
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Call(Call),
}

/// Literal in its core wasm representation (`bool`/`u32` are carried as `I32`,
/// `u64` as `I64`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Const {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

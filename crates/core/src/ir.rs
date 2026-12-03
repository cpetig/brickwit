//! Typed intermediate representation.
//!
//! The IR is the only thing codegen sees. Every node keeps the id of the Blockly
//! block it came from. It is deliberately structured (no gotos), so codegen maps
//! it straight onto wasm blocks and loops.
//!
//! # Value model (M3)
//!
//! Types are [`Ty`] trees (`types` module). Every value has a single *internal* wasm
//! representation, independent of how it crosses a component boundary:
//!
//! * **Scalars** (`bool`, integers, floats, `char`, enums, flags) are one wasm value:
//!   `i32` for everything up to 32 bits (small signed ints sign-extended, small
//!   unsigned zero-extended, enums as their case index, flags as a bitmask), `i64`,
//!   `f32`, `f64`.
//! * **Memory values** (`string`, `list<T>`, records, tuples, variants, `option`,
//!   `result`) are an `i32` *address* of the value laid out exactly as the canonical
//!   ABI stores it in memory (a string/list is the 8-byte `(ptr, len)` cell, a variant
//!   is its discriminant plus payload, ...). Field/element access of a compound is the
//!   address plus an offset (zero-copy, nested values are inline); loading a scalar
//!   reads memory. Values are immutable, so sharing addresses is safe and assignment is
//!   an address copy. Construction allocates from the bump allocator (`cabi_realloc`,
//!   never freed). Variables of memory types start out as a zeroed value (empty
//!   string/list, first case of a variant, ...).
//!
//! Flattening happens only at the boundary of exports (lifting params, lowering the
//! result) and import calls (lowering args, lifting the result); because the internal
//! form *is* the memory form, spilled parameters and return pointers need no copying.
//!
//! # Resources and handles (M5)
//!
//! Handles (`own<R>` = [`Ty::Resource`], `borrow<R>` = [`Ty::Borrow`]) are scalars: one
//! `i32` that is exactly what the canonical ABI passes across the boundary.
//!
//! * **Imported resources** (defined by an interface the component imports, or any
//!   resource seen from a notebook cell): an `own` handle is an index into the
//!   component's handle table, handed out by the host (constructors, results) and
//!   consumed by `[resource-drop]<name>` (module `<iface>`). A `borrow` parameter of an
//!   import is the same index: *an own handle may be used where a borrow is expected*
//!   (implicit borrow, [`ExprKind::Borrow`] is a no-op). An export that receives a
//!   `borrow<R>` parameter of an imported resource gets a fresh table index that the
//!   canonical ABI requires to be dropped before the export returns; codegen calls
//!   `[resource-drop]` on every such parameter at each return of the function.
//! * **Exported resources** (defined by an interface the component exports): the
//!   *representation* (`rep`) is the address of an 8-byte cell in linear memory that
//!   holds the address of the current *state value* (the value's canonical memory form;
//!   scalar states are boxed first). Replacing the state writes a new address into the
//!   cell, so state values stay immutable. An `own` handle is a table index created by
//!   `[export]<iface>`/`[resource-new](rep)` ([`ExprKind::ResourceNew`]); a `borrow` of
//!   an exported resource inside its implementation is the `rep` itself (the canonical
//!   ABI passes the rep to the implementing component). Turning an own handle into a
//!   borrow therefore calls `[resource-rep]` ([`ExprKind::Borrow`]), which traps for a
//!   handle that was moved away or dropped. State access loads the cell
//!   ([`ExprKind::ResourceState`], [`StmtKind::SetState`]). Dropping an own handle calls
//!   `[resource-drop]`, which runs the (no-op) `[dtor]` export.
//!
//! The IR does not check linearity: a moved or dropped handle that is used again traps in
//! the host/runtime. Own handles that are never dropped leak.
//!
//! Growth path: async adds suspending calls (a flag on [`Call`] / [`FuncDecl`]).

use std::rc::Rc;

pub use crate::types::{Resource, Ty};

/// What kind of function a [`FuncDecl`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuncKind {
    Freestanding,
    Constructor,
    Method,
    Static,
}

impl FuncKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FuncKind::Freestanding => "freestanding",
            FuncKind::Constructor => "constructor",
            FuncKind::Method => "method",
            FuncKind::Static => "static",
        }
    }
}

/// The resources a module deals with (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct Resources {
    /// Resources the module implements; each maps to the type of its state value.
    pub exported: Vec<(Rc<Resource>, Ty)>,
    /// Resources the module only uses; `[resource-drop]` is imported for each.
    pub imported: Vec<Rc<Resource>>,
}

impl Resources {
    pub fn state(&self, key: &str) -> Option<&Ty> {
        self.exported
            .iter()
            .find(|(r, _)| r.key == key)
            .map(|(_, t)| t)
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
    /// The WIT function name (`[method]counter.add` for resource functions).
    pub name: String,
    pub kind: FuncKind,
    /// The resource a constructor, method or static function belongs to.
    pub resource: Option<Rc<Resource>>,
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
    /// Drops an own handle (`[resource-drop]`).
    ResourceDrop(Expr),
    /// Replaces the state of an exported resource: `handle` is a `borrow<R>` expression
    /// (see [`ExprKind::Borrow`]), `value` has the state type.
    SetState {
        handle: Expr,
        value: Expr,
    },
    /// Traps (`unreachable`); used after a failed notebook assertion was reported.
    Trap,
    /// Runs the bodies of the listed cases (others do nothing). `value` is an enum,
    /// variant, option or result; `binding` receives the case payload.
    Match {
        value: Expr,
        cases: Vec<MatchCase>,
        /// Every case of the type is listed.
        exhaustive: bool,
    },
    /// Runs `body` for every element of `list`, bound to `var`.
    ForEach {
        var: LocalId,
        list: Expr,
        body: Vec<Stmt>,
    },
}

#[derive(Debug)]
pub struct MatchCase {
    /// Case index (discriminant).
    pub index: u32,
    pub binding: Option<LocalId>,
    pub body: Vec<Stmt>,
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
    /// String literal (UTF-8).
    Str(String),
    TextJoin(Box<Expr>, Box<Expr>),
    /// Length in bytes (`u32`).
    TextLength(Box<Expr>),
    /// `list<T>` (`T` from the expression type) from its items.
    ListNew(Vec<Expr>),
    ListLength(Box<Expr>),
    /// Element at index (`u32`); traps when out of range.
    ListGet(Box<Expr>, Box<Expr>),
    /// A new list: the list with the item appended.
    ListAppend(Box<Expr>, Box<Expr>),
    /// Record (fields in declaration order) or tuple (elements in order).
    Aggregate(Vec<Expr>),
    /// Field / element `index` of a record or tuple.
    Field(Box<Expr>, u32),
    /// A case of a variant, `option` or `result` (enums are `Const`s).
    Variant {
        case: u32,
        payload: Option<Box<Expr>>,
    },
    /// Whether any flag in the mask is set.
    FlagsHas(Box<Expr>, u32),
    /// Own handle -> `borrow<R>` (the implicit borrow). A no-op for imported resources,
    /// `[resource-rep]` for exported ones.
    Borrow(Box<Expr>),
    /// A new handle of an exported resource with the given state (a value of the
    /// resource's state type).
    ResourceNew(Box<Expr>),
    /// The state of an exported resource; the operand is a `borrow<R>` expression.
    ResourceState(Box<Expr>),
}

/// Literal in its core wasm representation (`bool`, `char`, enums, flags and integers up
/// to 32 bits are carried as `I32`; 64-bit integers as `I64`).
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

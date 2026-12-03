//! Lowers Blockly blocks to the typed IR while type checking.
//!
//! Checking is bidirectional: expressions are inferred bottom-up, and a type
//! `hint` flows downwards so untyped literals (`math_number`) pick up the type
//! of their context. Every error carries the offending block's id.

use crate::blockly::{Block, Workspace};
use crate::error::{CompileError, Result};
use crate::ir::*;
use crate::types::TypeTable;
use serde_json::Value;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

/// Checks one workspace and lowers its `cm_function` block to IR.
/// `exports` are the exported functions of the world (the function is matched by export
/// key), `imports` the functions it imports (`cm_call` blocks refer to them), `resources`
/// the resources the module implements (with their state types) or uses.
pub fn check_workspace(
    ws: &Workspace,
    exports: &[FuncDecl],
    imports: &[FuncDecl],
    types: &TypeTable,
    resources: &Resources,
) -> Result<Function> {
    let mut hats = ws.blocks.blocks.iter().filter(|b| b.ty == "cm_function");
    let hat = hats
        .next()
        .ok_or_else(|| CompileError::new("workspace has no cm_function block"))?;
    if let Some(extra) = hats.next() {
        return Err(CompileError::at(
            &extra.id,
            "only one cm_function block is allowed per workspace",
        ));
    }
    let name = require_field(hat, "NAME")?;
    let decl = exports.iter().find(|d| d.key() == name).ok_or_else(|| {
        CompileError::at(
            &hat.id,
            format!("the world exports no function named '{name}'"),
        )
    })?;
    let sig = decl.sig.as_ref().map_err(|reason| {
        CompileError::at(&hat.id, format!("cannot implement '{name}': {reason}"))
    })?;

    let mut locals = Vec::new();
    let mut vars = HashMap::new();
    for v in &ws.variables {
        let ty = types.parse(&v.ty).map_err(|e| {
            CompileError::new(format!(
                "variable '{}' has unsupported type '{}': {e}",
                v.name, v.ty
            ))
        })?;
        vars.insert(v.id.as_str(), (LocalId(locals.len() as u32), ty.clone()));
        locals.push(ty);
    }

    let checker = Checker {
        sig,
        imports,
        vars,
        types,
        resources,
        cell: None,
        is_async: decl.is_async,
        loops: Cell::new(0),
    };
    let body = checker.stmts(hat.input("BODY"))?;
    if sig.result.is_some() && !always_returns(&body) {
        return Err(CompileError::at(
            &hat.id,
            format!("function '{name}' does not return a value on every path"),
        ));
    }
    Ok(Function {
        key: name.to_owned(),
        iface: decl.iface.clone(),
        name: decl.name.clone(),
        is_async: decl.is_async,
        sig: sig.clone(),
        locals,
        body,
    })
}

/// What a notebook cell may call besides the world's functions.
pub struct CellEnv {
    /// Earlier cells by name: index of the `cell-<name>` import and the cell's result type.
    pub refs: HashMap<String, (usize, Ty)>,
    /// Index of the `assert-failed` import.
    pub assert_failed: usize,
}

/// Checks one notebook cell (workspace with a `cm_cell` block) and lowers it to the IR
/// function `run`. The result type is inferred from the `VALUE` input (synthesis mode:
/// literals default as usual); without a `VALUE` the function returns nothing.
/// `imports` are the functions the cell may call (as indexed by `Call::import`).
pub fn check_cell(
    ws: &Workspace,
    imports: &[FuncDecl],
    types: &TypeTable,
    env: &CellEnv,
) -> Result<Function> {
    let mut hats = ws.blocks.blocks.iter().filter(|b| b.ty == "cm_cell");
    let hat = hats
        .next()
        .ok_or_else(|| CompileError::new("workspace has no cm_cell block"))?;
    if let Some(extra) = hats.next() {
        return Err(CompileError::at(
            &extra.id,
            "only one cm_cell block is allowed per workspace",
        ));
    }
    let mut locals = Vec::new();
    let mut vars = HashMap::new();
    for v in &ws.variables {
        let ty = types.parse(&v.ty).map_err(|e| {
            CompileError::new(format!(
                "variable '{}' has unsupported type '{}': {e}",
                v.name, v.ty
            ))
        })?;
        vars.insert(v.id.as_str(), (LocalId(locals.len() as u32), ty.clone()));
        locals.push(ty);
    }
    let sig = Signature {
        params: Vec::new(),
        result: None,
    };
    // The cell implements no resources: all resources are imported ones to it.
    let resources = Resources::default();
    let is_async = ws.blocks.blocks.iter().any(|b| blocks_async(b, imports));
    let checker = Checker {
        sig: &sig,
        imports,
        vars,
        types,
        resources: &resources,
        cell: Some(env),
        is_async,
        loops: Cell::new(0),
    };
    let mut body = checker.stmts(hat.input("BODY"))?;
    let mut result = None;
    if let Some(v) = hat.input("VALUE") {
        let e = checker.expr(v, None)?;
        result = Some(e.ty.clone());
        body.push(Stmt {
            block_id: v.id.clone(),
            kind: StmtKind::Return(Some(e)),
        });
    }
    Ok(Function {
        key: "run".to_owned(),
        iface: None,
        name: "run".to_owned(),
        is_async,
        sig: Signature {
            params: Vec::new(),
            result,
        },
        locals,
        body,
    })
}

/// Blocks that may wait: reads and writes of streams and futures, and calls of async
/// functions. A notebook cell using one of them is lifted async.
fn blocks_async(b: &Block, imports: &[FuncDecl]) -> bool {
    b.chain().any(|b| {
        let blocking = match b.ty.as_str() {
            "cm_stream_read" | "cm_stream_write" | "cm_stream_for_each" | "cm_select"
            | "cm_future_read" | "cm_future_write" => true,
            "cm_call" => {
                let func = b.extra_state.get("func").and_then(Value::as_str);
                let iface = b.extra_state.get("iface").and_then(Value::as_str);
                imports.iter().any(|d| {
                    d.is_async && Some(d.name.as_str()) == func && d.iface.as_deref() == iface
                })
            }
            _ => false,
        };
        blocking
            || b.inputs.values().any(|i| {
                [&i.block, &i.shadow]
                    .into_iter()
                    .flatten()
                    .any(|c| blocks_async(c, imports))
            })
    })
}

fn always_returns(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match &s.kind {
        StmtKind::Return(_) | StmtKind::TaskReturn(_) => true,
        StmtKind::If {
            then, otherwise, ..
        } => always_returns(then) && always_returns(otherwise),
        StmtKind::Match {
            cases, exhaustive, ..
        } => *exhaustive && cases.iter().all(|c| always_returns(&c.body)),
        _ => false,
    })
}

struct Checker<'a> {
    sig: &'a Signature,
    imports: &'a [FuncDecl],
    vars: HashMap<&'a str, (LocalId, Ty)>,
    types: &'a TypeTable,
    resources: &'a Resources,
    /// Set when checking a notebook cell.
    cell: Option<&'a CellEnv>,
    /// The function is `async` (may block).
    is_async: bool,
    /// Number of enclosing loops (`break` / `continue` need one).
    loops: Cell<u32>,
}

/// A literal as written in the workspace, before it has a type.
enum Num {
    Int(i128),
    Float(f64),
}

impl Num {
    fn from_f64(f: f64) -> Num {
        if f.fract() == 0.0 && f.abs() < 9.0e18 {
            Num::Int(f as i128)
        } else {
            Num::Float(f)
        }
    }

    fn parse(v: Option<&Value>) -> Option<Num> {
        match v? {
            Value::Number(n) => match (n.as_i64(), n.as_u64()) {
                (Some(i), _) => Some(Num::Int(i.into())),
                (_, Some(u)) => Some(Num::Int(u.into())),
                _ => n.as_f64().map(Num::from_f64),
            },
            Value::String(s) => {
                let s = s.trim();
                s.parse::<i128>()
                    .ok()
                    .map(Num::Int)
                    .or_else(|| s.parse().ok().map(Num::from_f64))
            }
            _ => None,
        }
    }
}

fn require<'b>(block: &'b Block, input: &str) -> Result<&'b Block> {
    block.input(input).ok_or_else(|| {
        CompileError::at(
            &block.id,
            format!("missing input {input} on '{}' block", block.ty),
        )
    })
}

fn require_field<'b>(block: &'b Block, field: &str) -> Result<&'b str> {
    block.field_str(field).ok_or_else(|| {
        CompileError::at(
            &block.id,
            format!("missing field {field} on '{}' block", block.ty),
        )
    })
}

fn unknown_op(block: &Block, op: &str) -> CompileError {
    CompileError::at(
        &block.id,
        format!("unknown operator '{op}' on '{}' block", block.ty),
    )
}

fn display_key(iface: Option<&str>, func: &str) -> String {
    iface.map_or_else(|| func.to_owned(), |i| format!("{i}#{func}"))
}

/// The implicit own -> borrow conversion.
fn borrow(e: Expr) -> Expr {
    let Ty::Resource(r) = &e.ty else {
        unreachable!("only own handles are borrowed")
    };
    Expr {
        block_id: e.block_id.clone(),
        ty: Ty::Borrow(r.clone()),
        kind: ExprKind::Borrow(Box::new(e)),
    }
}

fn not(id: &str, e: Expr) -> Expr {
    Expr {
        block_id: id.to_owned(),
        ty: Ty::Bool,
        kind: ExprKind::Not(Box::new(e)),
    }
}

impl<'a> Checker<'a> {
    // ---- statements ----

    fn stmts(&self, first: Option<&Block>) -> Result<Vec<Stmt>> {
        first.map_or(Ok(Vec::new()), |b| {
            b.chain().map(|b| self.stmt(b)).collect()
        })
    }

    fn stmt(&self, b: &Block) -> Result<Stmt> {
        let kind = match b.ty.as_str() {
            "cm_return" if self.cell.is_some() => {
                return Err(CompileError::at(
                    &b.id,
                    "return is not available in a cell; give the cell a result value instead",
                ));
            }
            "cm_assert" => {
                let env = self.cell.ok_or_else(|| {
                    CompileError::at(&b.id, "assertions are only available in notebook cells")
                })?;
                self.assert(b, env)?
            }
            "cm_return" => match (&self.sig.result, b.input("VALUE")) {
                (Some(ty), Some(v)) => StmtKind::Return(Some(self.typed_expr(v, ty)?)),
                (Some(_), None) => {
                    return Err(CompileError::at(
                        &b.id,
                        "missing input VALUE on 'cm_return' block",
                    ));
                }
                (None, None) => StmtKind::Return(None),
                (None, Some(_)) => {
                    return Err(CompileError::at(
                        &b.id,
                        "this function returns nothing, but a value is given",
                    ));
                }
            },
            "cm_task_return" => self.task_return(b)?,
            "cm_discard" => StmtKind::Discard(self.expr(require(b, "VALUE")?, None)?),
            "controls_flow_statements" => {
                if self.loops.get() == 0 {
                    return Err(CompileError::at(
                        &b.id,
                        "break and continue only work inside a loop",
                    ));
                }
                match require_field(b, "FLOW")? {
                    "BREAK" => StmtKind::Break,
                    "CONTINUE" => StmtKind::Continue,
                    other => return Err(unknown_op(b, other)),
                }
            }
            "cm_stream_new" | "cm_future_new" => self.handle_new(b)?,
            "cm_future_write" => {
                self.blocking(b)?;
                let future = self.expr(require(b, "FUTURE")?, None)?;
                let Ty::FutureWriter(payload) = &future.ty else {
                    return Err(CompileError::at(
                        &future.block_id,
                        format!("expected a future writer, found {}", future.ty),
                    ));
                };
                let value = self.payload_value(b, "VALUE", payload.as_deref())?;
                StmtKind::FutureWrite { future, value }
            }
            "cm_close" => {
                let h = self.expr(require(b, "HANDLE")?, None)?;
                if !h.ty.is_async_handle() {
                    return Err(CompileError::at(
                        &h.block_id,
                        format!("expected a stream or future end, found {}", h.ty),
                    ));
                }
                StmtKind::Close(h)
            }
            "cm_stream_for_each" => self.stream_for_each(b)?,
            "cm_select" => self.select(b)?,
            "variables_set" => {
                let (id, ty) = self.var(b)?;
                StmtKind::Set(id, self.typed_expr(require(b, "VALUE")?, &ty)?)
            }
            "cm_for_each" => self.for_each(b)?,
            "cm_resource_drop" => {
                let r = self.resource_type(b)?;
                StmtKind::ResourceDrop(self.typed_expr(require(b, "VALUE")?, &Ty::Resource(r))?)
            }
            "cm_resource_set_state" => {
                let r = self.resource_type(b)?;
                let state = self.state_type(b, &r)?;
                let handle = self.handle_input(b, "HANDLE", &r)?;
                let value = self.typed_expr(require(b, "VALUE")?, &state)?;
                StmtKind::SetState { handle, value }
            }
            "cm_match" => self.match_stmt(b)?,
            "controls_if" => self.if_chain(b)?,
            "cm_call" => {
                let (call, sig) = self.call(b)?;
                if sig.result.is_some() {
                    return Err(CompileError::at(
                        &b.id,
                        "the result of a call must be used (calls with a result are values; use a discard block to ignore it)",
                    ));
                }
                StmtKind::Expr(call)
            }
            "controls_whileUntil" => {
                let mut cond = self.typed_expr(require(b, "BOOL")?, &Ty::Bool)?;
                match require_field(b, "MODE")? {
                    "WHILE" => {}
                    "UNTIL" => cond = not(&b.id, cond),
                    other => return Err(unknown_op(b, other)),
                }
                StmtKind::While {
                    cond,
                    body: self.loop_body(b.input("DO"))?,
                }
            }
            other => {
                return Err(CompileError::at(
                    &b.id,
                    format!("unsupported statement block '{other}'"),
                ));
            }
        };
        Ok(Stmt {
            block_id: b.id.clone(),
            kind,
        })
    }

    /// `cm_assert`: `if !COND { assert-failed(MSG); trap }`.
    fn assert(&self, b: &Block, env: &CellEnv) -> Result<StmtKind> {
        let cond = self.typed_expr(require(b, "COND")?, &Ty::Bool)?;
        let msg = b.field_str("MSG").unwrap_or_default();
        let at = |kind| Stmt {
            block_id: b.id.clone(),
            kind,
        };
        let report = Call {
            import: env.assert_failed,
            args: vec![Expr {
                block_id: b.id.clone(),
                ty: Ty::String,
                kind: ExprKind::Str(msg.to_owned()),
            }],
        };
        Ok(StmtKind::If {
            cond: not(&b.id, cond),
            then: vec![at(StmtKind::Expr(report)), at(StmtKind::Trap)],
            otherwise: Vec::new(),
        })
    }

    /// `controls_if` with `elseIfCount` extra branches is lowered to nested `If`s.
    fn if_chain(&self, b: &Block) -> Result<StmtKind> {
        let extra = b
            .extra_state
            .get("elseIfCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let has_else = b
            .extra_state
            .get("hasElse")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut otherwise = if has_else {
            self.stmts(b.input("ELSE"))?
        } else {
            Vec::new()
        };
        for i in (1..=extra).rev() {
            let kind = self.branch(b, i, otherwise)?;
            otherwise = vec![Stmt {
                block_id: b.id.clone(),
                kind,
            }];
        }
        self.branch(b, 0, otherwise)
    }

    fn branch(&self, b: &Block, i: u64, otherwise: Vec<Stmt>) -> Result<StmtKind> {
        let cond = self.typed_expr(require(b, &format!("IF{i}"))?, &Ty::Bool)?;
        let then = self.stmts(b.input(&format!("DO{i}")))?;
        Ok(StmtKind::If {
            cond,
            then,
            otherwise,
        })
    }

    // ---- expressions ----

    fn var(&self, b: &Block) -> Result<(LocalId, Ty)> {
        let id = b.field_var_id("VAR").ok_or_else(|| {
            CompileError::at(&b.id, format!("missing variable on '{}' block", b.ty))
        })?;
        self.var_by_id(b, id)
    }

    fn var_by_id(&self, b: &Block, id: &str) -> Result<(LocalId, Ty)> {
        self.vars
            .get(id)
            .cloned()
            .ok_or_else(|| CompileError::at(&b.id, "reference to an undeclared variable"))
    }

    /// The type key in `extraState.type` of a generic block.
    fn block_type(&self, b: &Block) -> Result<Ty> {
        let key = b
            .extra_state
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| CompileError::at(&b.id, format!("'{}' block has no type", b.ty)))?;
        self.types
            .parse(key)
            .map_err(|e| CompileError::at(&b.id, format!("invalid type '{key}': {e}")))
    }

    /// `for each` over a list.
    fn for_each(&self, b: &Block) -> Result<StmtKind> {
        let list = self.expr(require(b, "LIST")?, None)?;
        let Ty::List(elem) = &list.ty else {
            return Err(CompileError::at(
                &list.block_id,
                format!("expected a list, found {}", list.ty),
            ));
        };
        let (var, var_ty) = self.var(b)?;
        if var_ty != **elem {
            return Err(CompileError::at(
                &b.id,
                format!("type mismatch: the loop variable is {var_ty} but the list holds {elem}"),
            ));
        }
        Ok(StmtKind::ForEach {
            var,
            list,
            body: self.loop_body(b.input("DO"))?,
        })
    }

    /// The statements of a loop body (`break` / `continue` are allowed inside).
    fn loop_body(&self, first: Option<&Block>) -> Result<Vec<Stmt>> {
        self.loops.set(self.loops.get() + 1);
        let body = self.stmts(first);
        self.loops.set(self.loops.get() - 1);
        body
    }

    /// Errors unless the function may block.
    fn blocking(&self, b: &Block) -> Result<()> {
        if self.is_async {
            Ok(())
        } else {
            Err(CompileError::at(
                &b.id,
                format!(
                    "'{}' may wait, so it is only allowed in an async function (this one is synchronous)",
                    b.ty
                ),
            ))
        }
    }

    /// Stream and future types must be reachable through a function of the world (the
    /// component model ties the built-ins to one).
    fn handle_type(&self, b: &Block, ty: &Ty) -> Result<()> {
        if self.types.anchors.contains_key(&ty.key()) {
            return Ok(());
        }
        Err(CompileError::at(
            &b.id,
            format!(
                "no function of the world mentions {ty}: the component model needs one to create or use it (add an import or export that uses {ty})"
            ),
        ))
    }

    /// An optional payload input (`VALUE`) matching the payload type of a stream/future.
    fn payload_value(&self, b: &Block, input: &str, payload: Option<&Ty>) -> Result<Option<Expr>> {
        match payload {
            Some(t) => Ok(Some(self.typed_expr(require(b, input)?, t)?)),
            None => {
                if b.input(input).is_some() {
                    return Err(CompileError::at(&b.id, "this stream carries no values"));
                }
                Ok(None)
            }
        }
    }

    /// `cm_task_return`: `task.return` and continue.
    fn task_return(&self, b: &Block) -> Result<StmtKind> {
        if !self.is_async || self.cell.is_some() {
            return Err(CompileError::at(
                &b.id,
                "task return is only available in async functions (and not in cells)",
            ));
        }
        match (&self.sig.result, b.input("VALUE")) {
            (Some(ty), Some(v)) => Ok(StmtKind::TaskReturn(Some(self.typed_expr(v, ty)?))),
            (Some(_), None) => Err(CompileError::at(
                &b.id,
                "missing input VALUE on 'cm_task_return' block",
            )),
            (None, None) => Ok(StmtKind::TaskReturn(None)),
            (None, Some(_)) => Err(CompileError::at(
                &b.id,
                "this function returns nothing, but a value is given",
            )),
        }
    }

    /// `cm_stream_new` / `cm_future_new`: creates both ends into two typed variables.
    fn handle_new(&self, b: &Block) -> Result<StmtKind> {
        let ty = self.block_type(b)?;
        let want_stream = b.ty == "cm_stream_new";
        let ok = if want_stream {
            matches!(ty, Ty::Stream(_))
        } else {
            matches!(ty, Ty::Future(_))
        };
        if !ok {
            return Err(CompileError::at(
                &b.id,
                format!(
                    "expected a {} type, found {ty}",
                    if want_stream { "stream" } else { "future" }
                ),
            ));
        }
        self.handle_type(b, &ty)?;
        let writer = match &ty {
            Ty::Stream(t) => Ty::StreamWriter(t.clone()),
            Ty::Future(t) => Ty::FutureWriter(t.clone()),
            _ => unreachable!(),
        };
        let var_field = |field: &str, want: &Ty| -> Result<LocalId> {
            let id = b.field_var_id(field).ok_or_else(|| {
                CompileError::at(
                    &b.id,
                    format!("missing variable {field} on '{}' block", b.ty),
                )
            })?;
            let (local, have) = self.var_by_id(b, id)?;
            if have != *want {
                return Err(CompileError::at(
                    &b.id,
                    format!("type mismatch: variable {field} must be {want}, but it is {have}"),
                ));
            }
            Ok(local)
        };
        Ok(StmtKind::HandleNew {
            read: var_field("READ", &ty)?,
            write: var_field("WRITE", &writer)?,
            ty,
        })
    }

    /// A stream reader input.
    fn stream_input(&self, b: &Block, input: &str) -> Result<Expr> {
        let e = self.expr(require(b, input)?, None)?;
        if matches!(e.ty, Ty::Stream(_)) {
            self.handle_type(b, &e.ty)?;
            Ok(e)
        } else {
            Err(CompileError::at(
                &e.block_id,
                format!("expected a stream (readable end), found {}", e.ty),
            ))
        }
    }

    fn stream_for_each(&self, b: &Block) -> Result<StmtKind> {
        self.blocking(b)?;
        let stream = self.stream_input(b, "STREAM")?;
        let var = match (stream.ty.payload(), b.field_var_id("VAR")) {
            (Some(t), Some(id)) => {
                let (local, have) = self.var_by_id(b, id)?;
                if have != *t {
                    return Err(CompileError::at(
                        &b.id,
                        format!(
                            "type mismatch: the stream carries {t}, but the variable is {have}"
                        ),
                    ));
                }
                Some(local)
            }
            (Some(_), None) => {
                return Err(CompileError::at(
                    &b.id,
                    format!("missing variable on '{}' block", b.ty),
                ));
            }
            (None, _) => None,
        };
        Ok(StmtKind::StreamForEach {
            var,
            stream,
            body: self.loop_body(b.input("DO"))?,
        })
    }

    fn select(&self, b: &Block) -> Result<StmtKind> {
        self.blocking(b)?;
        let listed = b
            .extra_state
            .get("branches")
            .and_then(Value::as_array)
            .ok_or_else(|| CompileError::at(&b.id, "select block lists no branches"))?;
        if listed.is_empty() {
            return Err(CompileError::at(&b.id, "select needs at least one stream"));
        }
        let mut branches = Vec::new();
        for (i, entry) in listed.iter().enumerate() {
            let stream = self.stream_input(b, &format!("STREAM{i}"))?;
            let var = match (
                stream.ty.payload(),
                entry.get("var").and_then(Value::as_str),
            ) {
                (Some(t), Some(id)) => {
                    let (local, have) = self.var_by_id(b, id)?;
                    if have != *t {
                        return Err(CompileError::at(
                            &b.id,
                            format!(
                                "type mismatch: branch {i} receives {t}, but the variable is {have}"
                            ),
                        ));
                    }
                    Some(local)
                }
                (Some(_), None) => {
                    return Err(CompileError::at(
                        &b.id,
                        format!("branch {i} needs a variable for the received value"),
                    ));
                }
                (None, _) => None,
            };
            branches.push(SelectBranch {
                stream,
                var,
                body: self.loop_body(b.input(&format!("DO{i}")))?,
            });
        }
        Ok(StmtKind::Select(branches))
    }

    /// `match` over an enum, variant, option or result.
    fn match_stmt(&self, b: &Block) -> Result<StmtKind> {
        let ty = self.block_type(b)?;
        let value = self.typed_expr(require(b, "VALUE")?, &ty)?;
        let names: Vec<(String, Option<Ty>)> = if let Some(cs) = ty.enum_cases() {
            cs.iter().map(|c| (c.clone(), None)).collect()
        } else if let Some(cs) = ty.cases() {
            cs
        } else {
            return Err(CompileError::at(
                &b.id,
                format!("cannot match on a value of type {ty}"),
            ));
        };
        let listed = b
            .extra_state
            .get("cases")
            .and_then(Value::as_array)
            .ok_or_else(|| CompileError::at(&b.id, "match block lists no cases"))?;
        let mut seen = HashSet::new();
        let mut cases = Vec::new();
        for (i, entry) in listed.iter().enumerate() {
            let name = entry
                .get("case")
                .and_then(Value::as_str)
                .ok_or_else(|| CompileError::at(&b.id, "match case without a name"))?;
            let (index, (_, payload)) = names
                .iter()
                .enumerate()
                .find(|(_, (n, _))| n == name)
                .ok_or_else(|| {
                    CompileError::at(&b.id, format!("type {ty} has no case '{name}'"))
                })?;
            if !seen.insert(index) {
                return Err(CompileError::at(
                    &b.id,
                    format!("case '{name}' is listed twice"),
                ));
            }
            let binding = match entry.get("var").and_then(Value::as_str) {
                None => None,
                Some(var) => {
                    let Some(payload) = payload else {
                        return Err(CompileError::at(
                            &b.id,
                            format!("case '{name}' has no payload to bind"),
                        ));
                    };
                    let (id, var_ty) = self.var_by_id(b, var)?;
                    if var_ty != *payload {
                        return Err(CompileError::at(
                            &b.id,
                            format!(
                                "type mismatch: case '{name}' carries {payload}, but the variable is {var_ty}"
                            ),
                        ));
                    }
                    Some(id)
                }
            };
            cases.push(MatchCase {
                index: index as u32,
                binding,
                body: self.stmts(b.input(&format!("DO{i}")))?,
            });
        }
        Ok(StmtKind::Match {
            value,
            exhaustive: seen.len() == names.len(),
            cases,
        })
    }

    /// Checks a `cm_call` block against the import it names.
    fn call(&self, b: &Block) -> Result<(Call, &'a Signature)> {
        let func = b
            .extra_state
            .get("func")
            .and_then(Value::as_str)
            .ok_or_else(|| CompileError::at(&b.id, "call block does not name a function"))?;
        let iface = b.extra_state.get("iface").and_then(Value::as_str);
        let (import, decl) = self
            .imports
            .iter()
            .enumerate()
            .find(|(_, d)| d.name == func && d.iface.as_deref() == iface)
            .ok_or_else(|| {
                CompileError::at(
                    &b.id,
                    format!(
                        "the world imports no function '{}'",
                        display_key(iface, func)
                    ),
                )
            })?;
        let sig = decl.sig.as_ref().map_err(|reason| {
            CompileError::at(
                &b.id,
                format!("cannot call '{}': {reason}", display_key(iface, func)),
            )
        })?;
        if decl.is_async && !self.is_async {
            return Err(CompileError::at(
                &b.id,
                format!(
                    "'{}' is an async function and may wait, so it can only be called from an async function (this one is synchronous)",
                    display_key(iface, func)
                ),
            ));
        }
        let given = b
            .inputs
            .iter()
            .filter(|(k, _)| k.starts_with("ARG") && b.input(k).is_some())
            .count();
        if given != sig.params.len() {
            return Err(CompileError::at(
                &b.id,
                format!(
                    "'{}' takes {} argument(s) but {given} given",
                    display_key(iface, func),
                    sig.params.len()
                ),
            ));
        }
        let args = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, (_, ty))| self.typed_expr(require(b, &format!("ARG{i}"))?, ty))
            .collect::<Result<_>>()?;
        Ok((Call { import, args }, sig))
    }

    /// The resource named by `extraState.type` of a resource block.
    fn resource_type(&self, b: &Block) -> Result<std::rc::Rc<Resource>> {
        let key = b
            .extra_state
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| CompileError::at(&b.id, format!("'{}' block has no type", b.ty)))?;
        self.types
            .resources
            .get(key)
            .cloned()
            .ok_or_else(|| CompileError::at(&b.id, format!("unknown resource '{key}'")))
    }

    /// The state type of resource `r`, which this module must implement.
    fn state_type(&self, b: &Block, r: &Resource) -> Result<Ty> {
        if self.cell.is_some() {
            return Err(CompileError::at(
                &b.id,
                format!(
                    "'{}' is not available in cells: a cell does not implement resource '{}'",
                    b.ty, r.key
                ),
            ));
        }
        self.resources.state(&r.key).cloned().ok_or_else(|| {
            CompileError::at(
                &b.id,
                format!(
                    "resource '{}' is imported, not implemented by this world: '{}' only works on exported resources",
                    r.key, b.ty
                ),
            )
        })
    }

    /// An input holding an own or borrowed handle of `r`, as a `borrow<r>` expression.
    fn handle_input(&self, b: &Block, input: &str, r: &std::rc::Rc<Resource>) -> Result<Expr> {
        let e = self.expr(require(b, input)?, None)?;
        match &e.ty {
            Ty::Borrow(x) if x == r => Ok(e),
            Ty::Resource(x) if x == r => Ok(borrow(e)),
            other => Err(CompileError::at(
                &e.block_id,
                format!(
                    "type mismatch: expected a handle of {}, found {other}",
                    r.key
                ),
            )),
        }
    }

    /// Infers `b` and requires it to have type `ty`. An own handle is accepted where a
    /// `borrow` of the same resource is expected (implicit borrow).
    fn typed_expr(&self, b: &Block, ty: &Ty) -> Result<Expr> {
        let e = self.expr(b, Some(ty))?;
        if e.ty == *ty {
            Ok(e)
        } else if let (Ty::Borrow(want), Ty::Resource(have)) = (ty, &e.ty)
            && want == have
        {
            Ok(borrow(e))
        } else {
            Err(CompileError::at(
                &e.block_id,
                format!("type mismatch: expected {ty}, found {}", e.ty),
            ))
        }
    }

    /// Infers the type of `b`; `hint` only influences untyped literals.
    fn expr(&self, b: &Block, hint: Option<&Ty>) -> Result<Expr> {
        let (ty, kind) = match b.ty.as_str() {
            "math_number" => self.number(b, hint)?,
            "logic_boolean" => {
                let v = match require_field(b, "BOOL")? {
                    "TRUE" => 1,
                    "FALSE" => 0,
                    other => return Err(unknown_op(b, other)),
                };
                (Ty::Bool, ExprKind::Const(Const::I32(v)))
            }
            "cm_cell_ref" => {
                let name = b
                    .extra_state
                    .get("cell")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CompileError::at(&b.id, "cell reference names no cell"))?;
                let (import, ty) = self
                    .cell
                    .and_then(|env| env.refs.get(name))
                    .ok_or_else(|| CompileError::at(&b.id, format!("unknown cell '{name}'")))?;
                (
                    ty.clone(),
                    ExprKind::Call(Call {
                        import: *import,
                        args: Vec::new(),
                    }),
                )
            }
            "cm_resource_new" => {
                let r = self.resource_type(b)?;
                let state = self.state_type(b, &r)?;
                let value = self.typed_expr(require(b, "STATE")?, &state)?;
                (Ty::Resource(r), ExprKind::ResourceNew(Box::new(value)))
            }
            "cm_resource_state" => {
                let r = self.resource_type(b)?;
                let state = self.state_type(b, &r)?;
                let handle = self.handle_input(b, "HANDLE", &r)?;
                (state, ExprKind::ResourceState(Box::new(handle)))
            }
            "cm_param" => {
                let name = require_field(b, "NAME")?;
                let (i, (_, ty)) = self
                    .sig
                    .params
                    .iter()
                    .enumerate()
                    .find(|(_, (n, _))| n == name)
                    .ok_or_else(|| {
                        CompileError::at(&b.id, format!("unknown parameter '{name}'"))
                    })?;
                (ty.clone(), ExprKind::Param(i as u32))
            }
            "variables_get" => {
                let (id, ty) = self.var(b)?;
                (ty, ExprKind::Local(id))
            }
            "cm_call" => {
                let (call, sig) = self.call(b)?;
                let ty = sig.result.clone().ok_or_else(|| {
                    CompileError::at(&b.id, "this function returns nothing, so it is no value")
                })?;
                (ty, ExprKind::Call(call))
            }
            "math_arithmetic" => {
                let op = match require_field(b, "OP")? {
                    "ADD" => BinOp::Add,
                    "MINUS" => BinOp::Sub,
                    "MULTIPLY" => BinOp::Mul,
                    "DIVIDE" => BinOp::Div,
                    other => return Err(unknown_op(b, other)),
                };
                let (l, r) = self.operands(b, hint)?;
                if !l.ty.is_numeric() {
                    return Err(CompileError::at(&b.id, "arithmetic needs numeric operands"));
                }
                (l.ty.clone(), ExprKind::Binary(op, Box::new(l), Box::new(r)))
            }
            "logic_compare" => {
                let op = match require_field(b, "OP")? {
                    "EQ" => CmpOp::Eq,
                    "NEQ" => CmpOp::Ne,
                    "LT" => CmpOp::Lt,
                    "LTE" => CmpOp::Le,
                    "GT" => CmpOp::Gt,
                    "GTE" => CmpOp::Ge,
                    other => return Err(unknown_op(b, other)),
                };
                let (l, r) = self.operands(b, None)?;
                let ordered = l.ty.is_numeric() || l.ty == Ty::Char;
                let equatable = ordered || matches!(l.ty, Ty::Bool | Ty::String) || l.ty.is_enum();
                if !equatable {
                    return Err(CompileError::at(
                        &b.id,
                        format!("values of type {} cannot be compared", l.ty),
                    ));
                }
                if !ordered && !matches!(op, CmpOp::Eq | CmpOp::Ne) {
                    return Err(CompileError::at(
                        &b.id,
                        format!("{} values can only be compared for equality", l.ty),
                    ));
                }
                (Ty::Bool, ExprKind::Compare(op, Box::new(l), Box::new(r)))
            }
            "logic_operation" => {
                let l = Box::new(self.typed_expr(require(b, "A")?, &Ty::Bool)?);
                let r = Box::new(self.typed_expr(require(b, "B")?, &Ty::Bool)?);
                match require_field(b, "OP")? {
                    "AND" => (Ty::Bool, ExprKind::And(l, r)),
                    "OR" => (Ty::Bool, ExprKind::Or(l, r)),
                    other => return Err(unknown_op(b, other)),
                }
            }
            "logic_negate" => {
                return Ok(not(&b.id, self.typed_expr(require(b, "BOOL")?, &Ty::Bool)?));
            }
            "text" => {
                let text = require_field(b, "TEXT")?;
                (Ty::String, ExprKind::Str(text.to_owned()))
            }
            "cm_text_join" => {
                let l = self.typed_expr(require(b, "A")?, &Ty::String)?;
                let r = self.typed_expr(require(b, "B")?, &Ty::String)?;
                (Ty::String, ExprKind::TextJoin(Box::new(l), Box::new(r)))
            }
            "cm_text_length" => {
                let v = self.typed_expr(require(b, "VALUE")?, &Ty::String)?;
                (Ty::U32, ExprKind::TextLength(Box::new(v)))
            }
            "cm_char" => {
                let text = require_field(b, "CHAR")?;
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => (Ty::Char, ExprKind::Const(Const::I32(c as i32))),
                    _ => {
                        return Err(CompileError::at(
                            &b.id,
                            "a char block needs exactly one Unicode character",
                        ));
                    }
                }
            }
            "cm_list_create" => {
                let ty = self.block_type(b)?;
                let (Ty::List(elem) | Ty::FixedList(elem, _)) = &ty else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a list type, found {ty}"),
                    ));
                };
                let n = self.count(b, "itemCount", "ITEM");
                if let Ty::FixedList(_, len) = &ty
                    && n != *len as usize
                {
                    return Err(CompileError::at(
                        &b.id,
                        format!("{ty} needs exactly {len} items, but the block has {n}"),
                    ));
                }
                let items = (0..n)
                    .map(|i| self.typed_expr(require(b, &format!("ITEM{i}"))?, elem))
                    .collect::<Result<_>>()?;
                (ty.clone(), ExprKind::ListNew(items))
            }
            "cm_list_length" => {
                let (list, _) = self.list_input(b, "VALUE")?;
                (Ty::U32, ExprKind::ListLength(Box::new(list)))
            }
            "cm_list_get" => {
                let (list, elem) = self.list_input(b, "LIST")?;
                let index = self.typed_expr(require(b, "INDEX")?, &Ty::U32)?;
                (elem, ExprKind::ListGet(Box::new(list), Box::new(index)))
            }
            "cm_list_append" => {
                let (list, elem) = self.list_input(b, "LIST")?;
                if matches!(list.ty, Ty::FixedList(..)) {
                    return Err(CompileError::at(
                        &b.id,
                        format!("{} has a fixed length, so nothing can be appended", list.ty),
                    ));
                }
                let item = self.typed_expr(require(b, "ITEM")?, &elem)?;
                (
                    list.ty.clone(),
                    ExprKind::ListAppend(Box::new(list), Box::new(item)),
                )
            }
            "cm_record" => {
                let ty = self.block_type(b)?;
                let (Some(_), Some(fields)) = (ty.field_names(), ty.fields()) else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a record type, found {ty}"),
                    ));
                };
                let values = fields
                    .iter()
                    .enumerate()
                    .map(|(i, t)| self.typed_expr(require(b, &format!("FIELD{i}"))?, t))
                    .collect::<Result<_>>()?;
                (ty, ExprKind::Aggregate(values))
            }
            "cm_field" => {
                let ty = self.block_type(b)?;
                let name = b
                    .extra_state
                    .get("field")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CompileError::at(&b.id, "field block names no field"))?;
                let (Some(names), Some(fields)) = (ty.field_names(), ty.fields()) else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a record type, found {ty}"),
                    ));
                };
                let i = names.iter().position(|n| n == name).ok_or_else(|| {
                    CompileError::at(&b.id, format!("record {ty} has no field '{name}'"))
                })?;
                let v = self.typed_expr(require(b, "VALUE")?, &ty)?;
                (fields[i].clone(), ExprKind::Field(Box::new(v), i as u32))
            }
            "cm_tuple" => {
                let ty = self.block_type(b)?;
                let Ty::Tuple(items) = &ty else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a tuple type, found {ty}"),
                    ));
                };
                let values = items
                    .iter()
                    .enumerate()
                    .map(|(i, t)| self.typed_expr(require(b, &format!("ITEM{i}"))?, t))
                    .collect::<Result<_>>()?;
                (ty.clone(), ExprKind::Aggregate(values))
            }
            "cm_tuple_get" => {
                let ty = self.block_type(b)?;
                let Ty::Tuple(items) = &ty else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a tuple type, found {ty}"),
                    ));
                };
                let i = b
                    .extra_state
                    .get("index")
                    .and_then(Value::as_u64)
                    .filter(|i| (*i as usize) < items.len())
                    .ok_or_else(|| {
                        CompileError::at(&b.id, format!("tuple index out of range for {ty}"))
                    })? as usize;
                let v = self.typed_expr(require(b, "VALUE")?, &ty)?;
                (items[i].clone(), ExprKind::Field(Box::new(v), i as u32))
            }
            "cm_variant" => self.variant(b)?,
            "cm_flags" => {
                let ty = self.block_type(b)?;
                let Some(names) = ty.flag_names() else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a flags type, found {ty}"),
                    ));
                };
                let set = b
                    .extra_state
                    .get("set")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                let mut mask = 0u32;
                for f in set {
                    let name = f.as_str().unwrap_or_default();
                    mask |= self.flag_bit(b, names, name, &ty)?;
                }
                (ty.clone(), ExprKind::Const(Const::I32(mask as i32)))
            }
            "cm_stream_write" => {
                self.blocking(b)?;
                let stream = self.expr(require(b, "STREAM")?, None)?;
                let Ty::StreamWriter(payload) = &stream.ty else {
                    return Err(CompileError::at(
                        &stream.block_id,
                        format!("expected a stream writer, found {}", stream.ty),
                    ));
                };
                self.handle_type(b, &stream.ty.reader().expect("a writer has a reader type"))?;
                let value = self.payload_value(b, "VALUE", payload.as_deref())?;
                (
                    Ty::Bool,
                    ExprKind::StreamWrite(Box::new(stream), value.map(Box::new)),
                )
            }
            "cm_stream_read" => {
                self.blocking(b)?;
                let stream = self.stream_input(b, "STREAM")?;
                let ty = match stream.ty.payload() {
                    Some(t) => Ty::Option(std::rc::Rc::new(t.clone())),
                    None => Ty::Bool,
                };
                (ty, ExprKind::StreamRead(Box::new(stream)))
            }
            "cm_future_read" => {
                self.blocking(b)?;
                let future = self.expr(require(b, "FUTURE")?, None)?;
                if !matches!(future.ty, Ty::Future(_)) {
                    return Err(CompileError::at(
                        &future.block_id,
                        format!("expected a future (readable end), found {}", future.ty),
                    ));
                }
                self.handle_type(b, &future.ty)?;
                let ty = match future.ty.payload() {
                    Some(t) => Ty::Option(std::rc::Rc::new(t.clone())),
                    None => Ty::Bool,
                };
                (ty, ExprKind::FutureRead(Box::new(future)))
            }
            "cm_flags_has" => {
                let ty = self.block_type(b)?;
                let Some(names) = ty.flag_names() else {
                    return Err(CompileError::at(
                        &b.id,
                        format!("expected a flags type, found {ty}"),
                    ));
                };
                let name = b
                    .extra_state
                    .get("flag")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mask = self.flag_bit(b, names, name, &ty)?;
                let v = self.typed_expr(require(b, "VALUE")?, &ty)?;
                (Ty::Bool, ExprKind::FlagsHas(Box::new(v), mask))
            }
            other => {
                return Err(CompileError::at(
                    &b.id,
                    format!("unsupported value block '{other}'"),
                ));
            }
        };
        Ok(Expr {
            block_id: b.id.clone(),
            ty,
            kind,
        })
    }

    /// Checks the `A`/`B` inputs of a binary block so both get the same type.
    /// A literal operand adopts the type of the other side.
    fn operands(&self, b: &Block, hint: Option<&Ty>) -> Result<(Expr, Expr)> {
        let (a, c) = (require(b, "A")?, require(b, "B")?);
        let is_lit = |x: &Block| x.ty == "math_number";
        let (l, r) = if is_lit(a) && !is_lit(c) {
            let r = self.expr(c, hint)?;
            (self.expr(a, Some(&r.ty))?, r)
        } else {
            let l = self.expr(a, hint)?;
            let r = self.expr(c, Some(&l.ty))?;
            (l, r)
        };
        if l.ty != r.ty {
            return Err(CompileError::at(
                &b.id,
                format!("type mismatch: operands are {} and {}", l.ty, r.ty),
            ));
        }
        Ok((l, r))
    }

    /// Number of positional inputs (`PREFIX0..`): `extraState[count_key]`, else the
    /// number of connected ones.
    fn count(&self, b: &Block, count_key: &str, prefix: &str) -> usize {
        match b.extra_state.get(count_key).and_then(Value::as_u64) {
            Some(n) => n as usize,
            None => (0..)
                .take_while(|i| b.input(&format!("{prefix}{i}")).is_some())
                .count(),
        }
    }

    /// Infers a list-typed input; returns the list expression and its element type.
    fn list_input(&self, b: &Block, input: &str) -> Result<(Expr, Ty)> {
        let list = self.expr(require(b, input)?, None)?;
        match &list.ty {
            Ty::List(elem) | Ty::FixedList(elem, _) => {
                let elem = (**elem).clone();
                Ok((list, elem))
            }
            other => Err(CompileError::at(
                &list.block_id,
                format!("expected a list, found {other}"),
            )),
        }
    }

    fn flag_bit(&self, b: &Block, names: &[String], name: &str, ty: &Ty) -> Result<u32> {
        names
            .iter()
            .position(|n| n == name)
            .map(|i| 1u32 << i)
            .ok_or_else(|| CompileError::at(&b.id, format!("flags {ty} has no flag '{name}'")))
    }

    /// `cm_variant`: a case of an enum, variant, option or result.
    fn variant(&self, b: &Block) -> Result<(Ty, ExprKind)> {
        let ty = self.block_type(b)?;
        let case = b
            .extra_state
            .get("case")
            .and_then(Value::as_str)
            .ok_or_else(|| CompileError::at(&b.id, "variant block names no case"))?;
        let no_case = || CompileError::at(&b.id, format!("type {ty} has no case '{case}'"));
        if let Some(cs) = ty.enum_cases() {
            let i = cs.iter().position(|c| c == case).ok_or_else(no_case)?;
            if b.input("VALUE").is_some() {
                return Err(CompileError::at(&b.id, "enum cases carry no value"));
            }
            return Ok((ty.clone(), ExprKind::Const(Const::I32(i as i32))));
        }
        let cases = ty.cases().ok_or_else(|| {
            CompileError::at(&b.id, format!("expected a variant-like type, found {ty}"))
        })?;
        let (i, (_, payload)) = cases
            .iter()
            .enumerate()
            .find(|(_, (n, _))| n == case)
            .ok_or_else(no_case)?;
        let payload = match payload {
            Some(t) => Some(Box::new(self.typed_expr(require(b, "VALUE")?, t)?)),
            None => {
                if b.input("VALUE").is_some() {
                    return Err(CompileError::at(
                        &b.id,
                        format!("case '{case}' carries no value"),
                    ));
                }
                None
            }
        };
        Ok((
            ty.clone(),
            ExprKind::Variant {
                case: i as u32,
                payload,
            },
        ))
    }

    /// A literal takes the hinted integer or float type, else `f64` if fractional, else
    /// `s32`.
    fn number(&self, b: &Block, hint: Option<&Ty>) -> Result<(Ty, ExprKind)> {
        let err = |msg: String| CompileError::at(&b.id, msg);
        let num =
            Num::parse(b.field("NUM")).ok_or_else(|| err("missing or invalid NUM field".into()))?;
        let ty = hint
            .filter(|t| t.is_numeric())
            .cloned()
            .unwrap_or(match num {
                Num::Float(_) => Ty::F64,
                Num::Int(_) => Ty::S32,
            });
        let c = match (&ty, num) {
            (Ty::F32, Num::Int(i)) => Const::F32(i as f32),
            (Ty::F32, Num::Float(f)) => Const::F32(f as f32),
            (Ty::F64, Num::Int(i)) => Const::F64(i as f64),
            (Ty::F64, Num::Float(f)) => Const::F64(f),
            (_, Num::Float(_)) => {
                return Err(err(format!("fractional literal cannot be used as {ty}")));
            }
            (_, Num::Int(i)) => {
                let bits = ty.int_bits();
                let (lo, hi) = if ty.is_signed() {
                    (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
                } else {
                    (0, (1i128 << bits) - 1)
                };
                if i < lo || i > hi {
                    return Err(err(format!("literal {i} is out of range for {ty}")));
                }
                if bits <= 32 {
                    // Signed values are sign-extended, unsigned zero-extended (as i32 bits).
                    Const::I32(i as i64 as i32)
                } else {
                    Const::I64(i as i64)
                }
            }
        };
        Ok((ty, ExprKind::Const(c)))
    }
}

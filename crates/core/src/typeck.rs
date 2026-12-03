//! Lowers Blockly blocks to the typed IR while type checking.
//!
//! Checking is bidirectional: expressions are inferred bottom-up, and a type
//! `hint` flows downwards so untyped literals (`math_number`) pick up the type
//! of their context. Every error carries the offending block's id.

use crate::blockly::{Block, Workspace};
use crate::error::{CompileError, Result};
use crate::ir::*;
use serde_json::Value;
use std::collections::HashMap;

/// Checks one workspace and lowers its `cm_function` block to IR.
/// `exports` are the exported functions of the world (the function is matched by export
/// key), `imports` the functions it imports (`cm_call` blocks refer to them).
pub fn check_workspace(
    ws: &Workspace,
    exports: &[FuncDecl],
    imports: &[FuncDecl],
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
        let ty = Ty::from_wit_name(&v.ty).ok_or_else(|| {
            CompileError::new(format!(
                "variable '{}' has unsupported type '{}'",
                v.name, v.ty
            ))
        })?;
        vars.insert(v.id.as_str(), (LocalId(locals.len() as u32), ty));
        locals.push(ty);
    }

    let checker = Checker { sig, imports, vars };
    let body = checker.stmts(hat.input("BODY"))?;
    if sig.result.is_some() && !always_returns(&body) {
        return Err(CompileError::at(
            &hat.id,
            format!("function '{name}' does not return a value on every path"),
        ));
    }
    Ok(Function {
        key: name.to_owned(),
        sig: sig.clone(),
        locals,
        body,
    })
}

fn always_returns(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match &s.kind {
        StmtKind::Return(_) => true,
        StmtKind::If {
            then, otherwise, ..
        } => always_returns(then) && always_returns(otherwise),
        _ => false,
    })
}

struct Checker<'a> {
    sig: &'a Signature,
    imports: &'a [FuncDecl],
    vars: HashMap<&'a str, (LocalId, Ty)>,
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
            "cm_return" => match (self.sig.result, b.input("VALUE")) {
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
            "variables_set" => {
                let (id, ty) = self.var(b)?;
                StmtKind::Set(id, self.typed_expr(require(b, "VALUE")?, ty)?)
            }
            "controls_if" => self.if_chain(b)?,
            "cm_call" => {
                let (call, sig) = self.call(b)?;
                if sig.result.is_some() {
                    return Err(CompileError::at(
                        &b.id,
                        "the result of a call must be used (calls with a result are values)",
                    ));
                }
                StmtKind::Expr(call)
            }
            "controls_whileUntil" => {
                let mut cond = self.typed_expr(require(b, "BOOL")?, Ty::Bool)?;
                match require_field(b, "MODE")? {
                    "WHILE" => {}
                    "UNTIL" => cond = not(&b.id, cond),
                    other => return Err(unknown_op(b, other)),
                }
                StmtKind::While {
                    cond,
                    body: self.stmts(b.input("DO"))?,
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
        let cond = self.typed_expr(require(b, &format!("IF{i}"))?, Ty::Bool)?;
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
        self.vars
            .get(id)
            .copied()
            .ok_or_else(|| CompileError::at(&b.id, "reference to an undeclared variable"))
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
            .map(|(i, (_, ty))| self.typed_expr(require(b, &format!("ARG{i}"))?, *ty))
            .collect::<Result<_>>()?;
        Ok((Call { import, args }, sig))
    }

    /// Infers `b` and requires it to have type `ty`.
    fn typed_expr(&self, b: &Block, ty: Ty) -> Result<Expr> {
        let e = self.expr(b, Some(ty))?;
        if e.ty == ty {
            Ok(e)
        } else {
            Err(CompileError::at(
                &e.block_id,
                format!(
                    "type mismatch: expected {}, found {}",
                    ty.name(),
                    e.ty.name()
                ),
            ))
        }
    }

    /// Infers the type of `b`; `hint` only influences untyped literals.
    fn expr(&self, b: &Block, hint: Option<Ty>) -> Result<Expr> {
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
                (*ty, ExprKind::Param(i as u32))
            }
            "variables_get" => {
                let (id, ty) = self.var(b)?;
                (ty, ExprKind::Local(id))
            }
            "cm_call" => {
                let (call, sig) = self.call(b)?;
                let ty = sig.result.ok_or_else(|| {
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
                (l.ty, ExprKind::Binary(op, Box::new(l), Box::new(r)))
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
                if !l.ty.is_numeric() && !matches!(op, CmpOp::Eq | CmpOp::Ne) {
                    return Err(CompileError::at(
                        &b.id,
                        "bool values can only be compared for equality",
                    ));
                }
                (Ty::Bool, ExprKind::Compare(op, Box::new(l), Box::new(r)))
            }
            "logic_operation" => {
                let l = Box::new(self.typed_expr(require(b, "A")?, Ty::Bool)?);
                let r = Box::new(self.typed_expr(require(b, "B")?, Ty::Bool)?);
                match require_field(b, "OP")? {
                    "AND" => (Ty::Bool, ExprKind::And(l, r)),
                    "OR" => (Ty::Bool, ExprKind::Or(l, r)),
                    other => return Err(unknown_op(b, other)),
                }
            }
            "logic_negate" => {
                return Ok(not(&b.id, self.typed_expr(require(b, "BOOL")?, Ty::Bool)?));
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
    fn operands(&self, b: &Block, hint: Option<Ty>) -> Result<(Expr, Expr)> {
        let (a, c) = (require(b, "A")?, require(b, "B")?);
        let is_lit = |x: &Block| x.ty == "math_number";
        let (l, r) = if is_lit(a) && !is_lit(c) {
            let r = self.expr(c, hint)?;
            (self.expr(a, Some(r.ty))?, r)
        } else {
            let l = self.expr(a, hint)?;
            let r = self.expr(c, Some(l.ty))?;
            (l, r)
        };
        if l.ty != r.ty {
            return Err(CompileError::at(
                &b.id,
                format!(
                    "type mismatch: operands are {} and {}",
                    l.ty.name(),
                    r.ty.name()
                ),
            ));
        }
        Ok((l, r))
    }

    /// A literal takes the hinted numeric type, else `f64` if fractional, else `s32`.
    fn number(&self, b: &Block, hint: Option<Ty>) -> Result<(Ty, ExprKind)> {
        let err = |msg: String| CompileError::at(&b.id, msg);
        let num =
            Num::parse(b.field("NUM")).ok_or_else(|| err("missing or invalid NUM field".into()))?;
        let ty = hint.filter(|t| t.is_numeric()).unwrap_or(match num {
            Num::Float(_) => Ty::F64,
            Num::Int(_) => Ty::S32,
        });
        let c = match (ty, num) {
            (Ty::F32, Num::Int(i)) => Const::F32(i as f32),
            (Ty::F32, Num::Float(f)) => Const::F32(f as f32),
            (Ty::F64, Num::Int(i)) => Const::F64(i as f64),
            (Ty::F64, Num::Float(f)) => Const::F64(f),
            (_, Num::Float(_)) => {
                return Err(err(format!(
                    "fractional literal cannot be used as {}",
                    ty.name()
                )));
            }
            (_, Num::Int(i)) => {
                let out_of_range = || err(format!("literal {i} is out of range for {}", ty.name()));
                match ty {
                    Ty::S32 => Const::I32(i32::try_from(i).map_err(|_| out_of_range())?),
                    Ty::U32 => Const::I32(u32::try_from(i).map_err(|_| out_of_range())? as i32),
                    Ty::S64 => Const::I64(i64::try_from(i).map_err(|_| out_of_range())?),
                    Ty::U64 => Const::I64(u64::try_from(i).map_err(|_| out_of_range())? as i64),
                    _ => unreachable!("floats and bool handled above"),
                }
            }
        };
        Ok((ty, ExprKind::Const(c)))
    }
}

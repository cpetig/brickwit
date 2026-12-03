//! Lowers the typed IR to a core wasm module following the canonical ABI.
//!
//! The module exports each function under its export key (`calc`, `iface#calc`; flat
//! primitives need no lifting/lowering) and imports the world's supported imported
//! functions (module `$root` or the interface name, field = function name; the legacy
//! names `wit-component` expects), plus `memory` and a bump-allocator `cabi_realloc`, which the
//! component adapter requires and which later milestones use for strings/lists.

use crate::ir::*;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, EntityType, ExportKind, ExportSection, Function as WasmFunc,
    FunctionSection, GlobalSection, GlobalType, ImportSection, Instruction as I, MemorySection,
    MemoryType, Module, TypeSection, ValType,
};

const PAGE_SHIFT: i32 = 16;
/// First heap address handed out by the bump allocator (keeps 0 free as null).
const HEAP_START: i32 = 16;

fn func_type(types: &mut TypeSection, sig: &Signature) -> u32 {
    let params: Vec<_> = sig.params.iter().map(|(_, t)| val_type(*t)).collect();
    let results: Vec<_> = sig.result.map(val_type).into_iter().collect();
    types.ty().function(params, results);
    types.len() - 1
}

/// Builds the core module for the given functions. `imports` is the world's import list
/// (as indexed by [`Call::import`]); the ones with an unsupported signature are skipped.
pub fn module(funcs: &[Function], imports: &[FuncDecl]) -> Vec<u8> {
    let mut types = TypeSection::new();
    let mut import_section = ImportSection::new();
    let mut functions = FunctionSection::new();
    let mut exports = ExportSection::new();
    let mut code = CodeSection::new();

    // Imported functions come first in the function index space.
    let mut import_funcs = vec![None; imports.len()];
    let mut n_imports = 0;
    for (i, d) in imports.iter().enumerate() {
        let Ok(sig) = &d.sig else { continue };
        let ty = func_type(&mut types, sig);
        let module = d.iface.as_deref().unwrap_or("$root");
        import_section.import(module, &d.name, EntityType::Function(ty));
        import_funcs[i] = Some(n_imports);
        n_imports += 1;
    }

    for (i, f) in funcs.iter().enumerate() {
        let idx = n_imports + i as u32;
        functions.function(func_type(&mut types, &f.sig));
        exports.export(&f.key, ExportKind::Func, idx);
        code.function(&FuncGen::new(f, &import_funcs).finish());
    }

    // cabi_realloc(old_ptr, old_size, align, new_size) -> ptr
    let realloc_idx = n_imports + funcs.len() as u32;
    types.ty().function([ValType::I32; 4], [ValType::I32]);
    functions.function(types.len() - 1);
    exports.export("cabi_realloc", ExportKind::Func, realloc_idx);
    code.function(&realloc());
    exports.export("memory", ExportKind::Memory, 0);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut globals = GlobalSection::new();
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(HEAP_START),
    );

    let mut module = Module::new();
    module
        .section(&types)
        .section(&import_section)
        .section(&functions)
        .section(&memories)
        .section(&globals)
        .section(&exports)
        .section(&code);
    module.finish()
}

/// Bump allocator: never frees, grows the memory on demand, and copies
/// `min(old_size, new_size)` bytes when reallocating.
fn realloc() -> WasmFunc {
    // params: 0 old_ptr, 1 old_size, 2 align, 3 new_size; locals: 4 ptr, 5 end
    let mut f = WasmFunc::new([(2, ValType::I32)]);
    let mem_bytes = [I::MemorySize(0), I::I32Const(PAGE_SHIFT), I::I32Shl];
    let ins: Vec<I> = [
        // ptr = (heap + align - 1) & -align
        &[
            I::GlobalGet(0),
            I::LocalGet(2),
            I::I32Add,
            I::I32Const(1),
            I::I32Sub,
        ][..],
        &[
            I::I32Const(0),
            I::LocalGet(2),
            I::I32Sub,
            I::I32And,
            I::LocalSet(4),
        ],
        // end = ptr + new_size
        &[I::LocalGet(4), I::LocalGet(3), I::I32Add, I::LocalSet(5)],
        // if end > memory bytes: grow by ceil((end - bytes) / 64KiB) pages, trapping on failure
        &[I::LocalGet(5)],
        &mem_bytes,
        &[I::I32GtU, I::If(BlockType::Empty), I::LocalGet(5)],
        &mem_bytes,
        &[
            I::I32Sub,
            I::I32Const(0xffff),
            I::I32Add,
            I::I32Const(PAGE_SHIFT),
            I::I32ShrU,
            I::MemoryGrow(0),
        ],
        &[
            I::I32Const(-1),
            I::I32Eq,
            I::If(BlockType::Empty),
            I::Unreachable,
            I::End,
            I::End,
        ],
        // copy min(old_size, new_size) bytes from old_ptr to ptr
        &[
            I::LocalGet(4),
            I::LocalGet(0),
            I::LocalGet(1),
            I::LocalGet(3),
            I::LocalGet(1),
            I::LocalGet(3),
        ],
        &[
            I::I32LtU,
            I::Select,
            I::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            },
        ],
        // heap = end; return ptr
        &[I::LocalGet(5), I::GlobalSet(0), I::LocalGet(4), I::End],
    ]
    .concat();
    for i in &ins {
        f.instruction(i);
    }
    f
}

fn val_type(ty: Ty) -> ValType {
    match ty {
        Ty::Bool | Ty::S32 | Ty::U32 => ValType::I32,
        Ty::S64 | Ty::U64 => ValType::I64,
        Ty::F32 => ValType::F32,
        Ty::F64 => ValType::F64,
    }
}

struct FuncGen<'a> {
    func: &'a Function,
    /// Core function index of each import (`None` for unsupported ones).
    import_funcs: &'a [Option<u32>],
    out: WasmFunc,
}

impl<'a> FuncGen<'a> {
    fn new(func: &'a Function, import_funcs: &'a [Option<u32>]) -> Self {
        let locals: Vec<_> = func.locals.iter().map(|t| (1, val_type(*t))).collect();
        Self {
            func,
            import_funcs,
            out: WasmFunc::new(locals),
        }
    }

    fn finish(mut self) -> WasmFunc {
        self.stmts(&self.func.body);
        if self.func.sig.result.is_some() {
            // The checker proved every path returns; this keeps the body valid.
            self.out.instruction(&I::Unreachable);
        }
        self.out.instruction(&I::End);
        self.out
    }

    fn stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Set(id, value) => {
                self.expr(value);
                let idx = self.func.sig.params.len() as u32 + id.0;
                self.out.instruction(&I::LocalSet(idx));
            }
            StmtKind::Return(value) => {
                if let Some(v) = value {
                    self.expr(v);
                }
                self.out.instruction(&I::Return);
            }
            StmtKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.expr(cond);
                self.out.instruction(&I::If(BlockType::Empty));
                self.stmts(then);
                if !otherwise.is_empty() {
                    self.out.instruction(&I::Else);
                    self.stmts(otherwise);
                }
                self.out.instruction(&I::End);
            }
            StmtKind::While { cond, body } => {
                // block { loop { br_if 1 (!cond); body; br 0 } }
                self.out.instruction(&I::Block(BlockType::Empty));
                self.out.instruction(&I::Loop(BlockType::Empty));
                self.expr(cond);
                self.out.instruction(&I::I32Eqz);
                self.out.instruction(&I::BrIf(1));
                self.stmts(body);
                self.out.instruction(&I::Br(0));
                self.out.instruction(&I::End);
                self.out.instruction(&I::End);
            }
            StmtKind::Expr(call) => self.call(call),
        }
    }

    fn call(&mut self, call: &Call) {
        for a in &call.args {
            self.expr(a);
        }
        let idx = self.import_funcs[call.import].expect("typeck rejects unsupported imports");
        self.out.instruction(&I::Call(idx));
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Const(c) => {
                self.out.instruction(&match *c {
                    Const::I32(v) => I::I32Const(v),
                    Const::I64(v) => I::I64Const(v),
                    Const::F32(v) => I::F32Const(v.into()),
                    Const::F64(v) => I::F64Const(v.into()),
                });
            }
            ExprKind::Param(i) => {
                self.out.instruction(&I::LocalGet(*i));
            }
            ExprKind::Local(id) => {
                self.out
                    .instruction(&I::LocalGet(self.func.sig.params.len() as u32 + id.0));
            }
            ExprKind::Binary(op, l, r) => {
                self.expr(l);
                self.expr(r);
                self.out.instruction(&binary(*op, l.ty));
            }
            ExprKind::Compare(op, l, r) => {
                self.expr(l);
                self.expr(r);
                self.out.instruction(&compare(*op, l.ty));
            }
            ExprKind::And(l, r) => self.short_circuit(l, r, true),
            ExprKind::Or(l, r) => self.short_circuit(l, r, false),
            ExprKind::Call(call) => self.call(call),
            ExprKind::Not(x) => {
                self.expr(x);
                self.out.instruction(&I::I32Eqz);
            }
        }
    }

    /// `l && r` is `if l { r } else { 0 }`; `l || r` is `if l { 1 } else { r }`.
    fn short_circuit(&mut self, l: &Expr, r: &Expr, is_and: bool) {
        self.expr(l);
        self.out
            .instruction(&I::If(BlockType::Result(ValType::I32)));
        if is_and {
            self.expr(r);
        } else {
            self.out.instruction(&I::I32Const(1));
        }
        self.out.instruction(&I::Else);
        if is_and {
            self.out.instruction(&I::I32Const(0));
        } else {
            self.expr(r);
        }
        self.out.instruction(&I::End);
    }
}

fn binary(op: BinOp, ty: Ty) -> I<'static> {
    match (ty, op) {
        (Ty::S32 | Ty::U32, BinOp::Add) => I::I32Add,
        (Ty::S32 | Ty::U32, BinOp::Sub) => I::I32Sub,
        (Ty::S32 | Ty::U32, BinOp::Mul) => I::I32Mul,
        (Ty::S32, BinOp::Div) => I::I32DivS,
        (Ty::U32, BinOp::Div) => I::I32DivU,
        (Ty::S64 | Ty::U64, BinOp::Add) => I::I64Add,
        (Ty::S64 | Ty::U64, BinOp::Sub) => I::I64Sub,
        (Ty::S64 | Ty::U64, BinOp::Mul) => I::I64Mul,
        (Ty::S64, BinOp::Div) => I::I64DivS,
        (Ty::U64, BinOp::Div) => I::I64DivU,
        (Ty::F32, BinOp::Add) => I::F32Add,
        (Ty::F32, BinOp::Sub) => I::F32Sub,
        (Ty::F32, BinOp::Mul) => I::F32Mul,
        (Ty::F32, BinOp::Div) => I::F32Div,
        (Ty::F64, BinOp::Add) => I::F64Add,
        (Ty::F64, BinOp::Sub) => I::F64Sub,
        (Ty::F64, BinOp::Mul) => I::F64Mul,
        (Ty::F64, BinOp::Div) => I::F64Div,
        (Ty::Bool, _) => unreachable!("typeck rejects bool arithmetic"),
    }
}

fn compare(op: CmpOp, ty: Ty) -> I<'static> {
    use CmpOp::*;
    match ty {
        Ty::Bool | Ty::S32 | Ty::U32 => match (op, ty.is_signed()) {
            (Eq, _) => I::I32Eq,
            (Ne, _) => I::I32Ne,
            (Lt, true) => I::I32LtS,
            (Lt, false) => I::I32LtU,
            (Le, true) => I::I32LeS,
            (Le, false) => I::I32LeU,
            (Gt, true) => I::I32GtS,
            (Gt, false) => I::I32GtU,
            (Ge, true) => I::I32GeS,
            (Ge, false) => I::I32GeU,
        },
        Ty::S64 | Ty::U64 => match (op, ty.is_signed()) {
            (Eq, _) => I::I64Eq,
            (Ne, _) => I::I64Ne,
            (Lt, true) => I::I64LtS,
            (Lt, false) => I::I64LtU,
            (Le, true) => I::I64LeS,
            (Le, false) => I::I64LeU,
            (Gt, true) => I::I64GtS,
            (Gt, false) => I::I64GtU,
            (Ge, true) => I::I64GeS,
            (Ge, false) => I::I64GeU,
        },
        Ty::F32 => match op {
            Eq => I::F32Eq,
            Ne => I::F32Ne,
            Lt => I::F32Lt,
            Le => I::F32Le,
            Gt => I::F32Gt,
            Ge => I::F32Ge,
        },
        Ty::F64 => match op {
            Eq => I::F64Eq,
            Ne => I::F64Ne,
            Lt => I::F64Lt,
            Le => I::F64Le,
            Gt => I::F64Gt,
            Ge => I::F64Ge,
        },
    }
}

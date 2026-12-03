//! Lowers the typed IR to a core wasm module following the canonical ABI.
//!
//! Values use the internal representation described in [`crate::ir`]: scalars are wasm
//! values, everything else is the address of its canonical memory layout. Boundary code
//! (flattening, spilling, return pointers) lives in the "canonical ABI" section below:
//!
//! * every function body is compiled as an *internal* function taking and returning
//!   internal values; exports whose canonical signature differs get a thin exported
//!   wrapper that lifts the parameters (flat values are stored into fresh memory,
//!   spilled parameters are just addressed) and lowers the result (loaded flat, or the
//!   address returned as the return pointer);
//! * calls of imports lower each argument (loaded flat, or stored into a spilled
//!   parameter block) and lift the result (stored from flat into memory, or read back
//!   from the return pointer that was passed in).
//!
//! The module exports each function under its export key (`calc`, `iface#calc`) and
//! imports the world's supported imported functions (module `$root` or the interface
//! name, field = function name; the names `wit-component` expects), plus `memory` and a
//! bump-allocator `cabi_realloc`. String literals live in a static data segment.
//!
//! Resources (see the handle model in [`crate::ir`]): for every imported resource the
//! module imports `[resource-drop]<name>` from `<iface>`; for every exported resource it
//! imports `[resource-new]`, `[resource-rep]` and `[resource-drop]` from
//! `[export]<iface>` and exports a no-op `<iface>#[dtor]<name>`. Exported borrow
//! parameters of imported resources are dropped before the function returns.
//!
//! # Async (M6)
//!
//! Async exports are lifted *stackful*: the export is `[async-lift-stackful]<key>` and
//! takes the flat parameters (or a pointer to spilled ones) and returns nothing. The
//! result goes out through the `task.return` core import (module `[export]<iface>` or
//! `$root`, field `[task-return]<func>`, parameters = the flattened result). `cm_return`
//! lowers its value, calls `task.return` and exits the function (a trap-free `return`);
//! `cm_task_return` calls `task.return` and keeps running, which is how a function hands
//! out a stream and keeps feeding it. Falling off the end of a function without a result
//! calls `task.return()` implicitly.
//!
//! Calls of async imports use the async lowering `[async-lower]<name>` (module = interface
//! or `$root`): at most four flat parameters (else a pointer to spilled ones), a result
//! pointer when there is a result, and the returned status is `(subtask << 4) | state`.
//! A status below `RETURNED` (2) means the callee is still running: the call joins the
//! subtask to a fresh waitable set (`[waitable-set-new]`, `[waitable-join]`), blocks in
//! `[waitable-set-wait]` until its event arrives, then drops the subtask (`[subtask-drop]`)
//! and the set. Each wait owns its set, so interleaved stackful tasks cannot steal events.
//!
//! Streams and futures are i32 handles. Their built-ins are named
//! `[stream-new-<i>]<func>`, `[stream-read-<i>]<func>`, `[stream-write-<i>]<func>`,
//! `[stream-cancel-read-<i>]`, `[stream-drop-readable-<i>]`, `[stream-drop-writable-<i>]`
//! (and `[future-...]` likewise) where `<func>` is a function whose signature mentions the
//! type and `<i>` its index among the stream/future types of that function (wit-component
//! numbering). Reads and writes are non-blocking copies: a result of `BLOCKED`
//! (`0xffffffff`) is awaited through a waitable set like a subtask, otherwise the result
//! is `(progress << 4) | code` with code `COMPLETED` (0), `DROPPED` (1) or `CANCELLED` (2).
//! The last items of a stream can arrive together with `DROPPED`, so every handle has an
//! entry in a small "ended" byte table (lazily 4096 handles, global for others) and no
//! further read is attempted once the end was seen (reading after the drop was reported
//! traps). `cm_stream_for_each` is a read loop on that table; `cm_select` starts one read
//! per branch, waits for the first event on a shared waitable set, runs that branch and
//! cancels the other reads before leaving. `break`/`continue` compile to branches of
//! `block $break { loop { block $continue { body } ... } }`; their depth is computed
//! while generating the body.
//!
//! The module is generated twice: a dry run records which built-ins and helper functions
//! the body needs, and the second run emits only those imports.

use crate::ir::*;
use crate::types::{TypeTable, align_to, async_lower_sig, canon_sig, record_layout};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function as WasmFunc, FunctionSection, GlobalSection, GlobalType, ImportSection,
    Instruction as I, MemArg, MemArgTarget, MemorySection, MemoryType, Module, TypeSection,
    ValType,
};

const PAGE_SHIFT: i32 = 16;
/// Result of an async-lowered stream/future operation that cannot finish yet.
const BLOCKED: i32 = -1;
/// Subtask state: the async-lowered call has returned.
const SUBTASK_RETURNED: i32 = 2;
/// First address of the static data (keeps 0 free as null).
const DATA_START: u32 = 16;

/// The static data segment: string literals and their `(ptr, len)` cells.
#[derive(Default)]
struct Data {
    bytes: Vec<u8>,
    cells: HashMap<String, u32>,
}

impl Data {
    fn here(&self) -> u32 {
        DATA_START + self.bytes.len() as u32
    }

    /// Reserves 8 zeroed bytes (4-aligned) and returns their address.
    fn scratch(&mut self) -> u32 {
        while !self.here().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let at = self.here();
        self.bytes.extend_from_slice(&[0; 8]);
        at
    }

    /// Address of the string cell for `s`.
    fn string(&mut self, s: &str) -> u32 {
        if let Some(c) = self.cells.get(s) {
            return *c;
        }
        let ptr = self.here();
        self.bytes.extend_from_slice(s.as_bytes());
        while !self.here().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let cell = self.here();
        self.bytes.extend_from_slice(&ptr.to_le_bytes());
        self.bytes
            .extend_from_slice(&(s.len() as u32).to_le_bytes());
        self.cells.insert(s.to_owned(), cell);
        cell
    }
}

fn add_type(types: &mut TypeSection, params: Vec<ValType>, results: Vec<ValType>) -> u32 {
    types.ty().function(params, results);
    types.len() - 1
}

/// The internal wasm type of a value of type `ty`.
fn val_type(ty: &Ty) -> ValType {
    if ty.is_scalar() {
        ty.flat()[0]
    } else {
        ValType::I32
    }
}

/// Internal parameter and result types of a body. Async bodies return nothing: they
/// hand their result to `task.return`.
fn internal_sig(f: &Function) -> (Vec<ValType>, Vec<ValType>) {
    (
        f.sig.params.iter().map(|(_, t)| val_type(t)).collect(),
        if f.is_async {
            Vec::new()
        } else {
            f.sig.result.iter().map(val_type).collect()
        },
    )
}

fn param_tys(sig: &Signature) -> Vec<Ty> {
    sig.params.iter().map(|(_, t)| t.clone()).collect()
}

/// The canonical built-ins a module imports besides the functions of the world (found by
/// a dry run of code generation, see [`module`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Intr {
    SetNew,
    SetWait,
    SetDrop,
    Join,
    SubtaskDrop,
    /// An operation on the stream/future type with the given reader type key.
    Op(Op, String),
    /// `task.return` of the async function `funcs[i]`.
    TaskReturn(usize),
    /// Not an import: the module needs the `ended` table helpers.
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Op {
    New,
    Read,
    Write,
    DropReadable,
    DropWritable,
    CancelRead,
}

/// Module, field and core signature of an intrinsic import.
fn intr_spec(
    i: &Intr,
    funcs: &[Function],
    types: &TypeTable,
) -> (String, String, Vec<ValType>, Vec<ValType>) {
    use ValType::{I32, I64};
    let root =
        |name: &str, p: Vec<ValType>, r: Vec<ValType>| ("$root".to_owned(), name.to_owned(), p, r);
    match i {
        Intr::SetNew => root("[waitable-set-new]", vec![], vec![I32]),
        Intr::SetWait => root("[waitable-set-wait]", vec![I32, I32], vec![I32]),
        Intr::SetDrop => root("[waitable-set-drop]", vec![I32], vec![]),
        Intr::Join => root("[waitable-join]", vec![I32, I32], vec![]),
        Intr::SubtaskDrop => root("[subtask-drop]", vec![I32], vec![]),
        Intr::Op(op, key) => {
            let a = &types.anchors[key];
            let stream = key.starts_with("stream");
            let n = if stream { 3 } else { 2 };
            let (name, p, r) = match op {
                Op::New => (&a.new, vec![], vec![I64]),
                Op::Read => (&a.read, vec![I32; n], vec![I32]),
                Op::Write => (&a.write, vec![I32; n], vec![I32]),
                Op::DropReadable => (&a.drop_readable, vec![I32], vec![]),
                Op::DropWritable => (&a.drop_writable, vec![I32], vec![]),
                Op::CancelRead => (&a.cancel_read, vec![I32], vec![I32]),
            };
            (a.module.clone(), name.clone(), p, r)
        }
        Intr::Ended => unreachable!("not an import"),
        Intr::TaskReturn(f) => {
            let f = &funcs[*f];
            let sig = canon_sig(
                &f.sig.result.iter().cloned().collect::<Vec<_>>(),
                None,
                true,
            );
            (
                format!("[export]{}", f.iface.as_deref().unwrap_or("$root")),
                format!("[task-return]{}", f.name),
                sig.params,
                vec![],
            )
        }
    }
}

/// Builds the core module for the given functions. `imports` is the world's import list
/// (as indexed by [`Call::import`]); the ones with an unsupported signature are skipped.
/// `resources` are the resources the module implements or uses, `types` holds the
/// canonical built-ins of the world's stream and future types.
///
/// The set of canonical built-ins (`waitable-set.*`, stream and future operations) the
/// bodies need is found by a dry run: the module is built once with placeholder indices
/// while the lookups are recorded, then again with the real ones.
pub fn module(
    funcs: &[Function],
    imports: &[FuncDecl],
    resources: &Resources,
    types: &TypeTable,
) -> Vec<u8> {
    let rec = RefCell::new(BTreeSet::new());
    build(funcs, imports, resources, types, Intrinsics::Record(&rec));
    let mut used = rec.into_inner();
    for (i, f) in funcs.iter().enumerate() {
        if f.is_async {
            used.insert(Intr::TaskReturn(i));
        }
    }
    build(funcs, imports, resources, types, Intrinsics::Final(&used))
}

/// How [`Ctx::intr`] resolves the built-ins.
#[derive(Clone, Copy)]
enum Intrinsics<'a> {
    /// Dry run: record the requests, answer with index 0.
    Record(&'a RefCell<BTreeSet<Intr>>),
    /// The set of built-ins to import (in order, after the other imports).
    Final(&'a BTreeSet<Intr>),
}

fn build(
    funcs: &[Function],
    imports: &[FuncDecl],
    resources: &Resources,
    types: &TypeTable,
    intrinsics: Intrinsics,
) -> Vec<u8> {
    let mut types_section = TypeSection::new();
    let mut import_section = ImportSection::new();
    let mut functions = FunctionSection::new();
    let mut exports = ExportSection::new();
    let mut code = CodeSection::new();

    // Imported functions come first in the function index space.
    let mut import_funcs = vec![None; imports.len()];
    let mut n_imports = 0;
    for (i, d) in imports.iter().enumerate() {
        let Ok(sig) = &d.sig else { continue };
        let (name, canon) = if d.is_async {
            (
                format!("[async-lower]{}", d.name),
                async_lower_sig(&param_tys(sig), sig.result.as_ref()),
            )
        } else {
            (
                d.name.clone(),
                canon_sig(&param_tys(sig), sig.result.as_ref(), true),
            )
        };
        let ty = add_type(&mut types_section, canon.params, canon.results);
        let module = d.iface.as_deref().unwrap_or("$root");
        import_section.import(module, &name, EntityType::Function(ty));
        import_funcs[i] = Some(n_imports);
        n_imports += 1;
    }
    // Resource intrinsics.
    let mut res_fns: HashMap<String, ResFns> = HashMap::new();
    let mut intrinsic =
        |module: &str, name: String, params: Vec<ValType>, results: Vec<ValType>| {
            let ty = add_type(&mut types_section, params, results);
            import_section.import(module, &name, EntityType::Function(ty));
            n_imports += 1;
            n_imports - 1
        };
    for r in &resources.imported {
        let drop = intrinsic(
            &r.iface,
            format!("[resource-drop]{}", r.name),
            vec![ValType::I32],
            vec![],
        );
        res_fns.insert(
            r.key.clone(),
            ResFns {
                exported: false,
                drop,
                new: 0,
                rep: 0,
            },
        );
    }
    for (r, _) in &resources.exported {
        let module = format!("[export]{}", r.iface);
        let (i32s, i32r) = (vec![ValType::I32], vec![ValType::I32]);
        let new = intrinsic(
            &module,
            format!("[resource-new]{}", r.name),
            i32s.clone(),
            i32r.clone(),
        );
        let rep = intrinsic(
            &module,
            format!("[resource-rep]{}", r.name),
            i32s.clone(),
            i32r,
        );
        let drop = intrinsic(&module, format!("[resource-drop]{}", r.name), i32s, vec![]);
        res_fns.insert(
            r.key.clone(),
            ResFns {
                exported: true,
                drop,
                new,
                rep,
            },
        );
    }
    // Canonical built-ins of async (see the module docs).
    let mut intr_fns: HashMap<Intr, u32> = HashMap::new();
    if let Intrinsics::Final(used) = intrinsics {
        for i in used.iter().filter(|i| **i != Intr::Ended) {
            let (module, name, p, r) = intr_spec(i, funcs, types);
            let idx = intrinsic(&module, name, p, r);
            intr_fns.insert(i.clone(), idx);
        }
    }

    // Function index space: imports, internal bodies, export wrappers, helpers.
    let needs_wrapper: Vec<bool> = funcs
        .iter()
        .map(|f| {
            let canon = canon_sig(&param_tys(&f.sig), f.sig.result.as_ref(), false);
            let (p, r) = internal_sig(f);
            f.is_async || canon.params != p || canon.results != r
        })
        .collect();
    let n_funcs = funcs.len() as u32;
    let n_wrappers = needs_wrapper.iter().filter(|w| **w).count() as u32;
    let realloc_idx = n_imports + n_funcs + n_wrappers;
    let wait_idx = realloc_idx + 2 + resources.exported.len() as u32;
    let has_wait = intr_fns.contains_key(&Intr::SetWait);
    let ended_idx = wait_idx + if has_wait { 2 } else { 0 };
    let has_ended = matches!(intrinsics, Intrinsics::Final(used) if used.contains(&Intr::Ended));
    let mut data = Data::default();
    let scratch = data.scratch();
    let ctx = Ctx {
        import_funcs: &import_funcs,
        imports,
        realloc: realloc_idx,
        str_eq: realloc_idx + 1,
        wait_handle_idx: wait_idx,
        wait_subtask_idx: wait_idx + 1,
        ended_get_idx: ended_idx,
        ended_set_idx: ended_idx + 1,
        scratch,
        res: &res_fns,
        intrinsics,
        intr_fns: &intr_fns,
    };

    for (i, f) in funcs.iter().enumerate() {
        let (p, r) = internal_sig(f);
        functions.function(add_type(&mut types_section, p, r));
        code.function(&FuncGen::body(&ctx, &mut data, f, i).finish());
        if !needs_wrapper[i] {
            exports.export(&f.key, ExportKind::Func, n_imports + i as u32);
        }
    }
    let mut next_wrapper = n_imports + n_funcs;
    for (i, f) in funcs.iter().enumerate() {
        if !needs_wrapper[i] {
            continue;
        }
        let canon = canon_sig(
            &param_tys(&f.sig),
            f.sig.result.as_ref().filter(|_| !f.is_async),
            false,
        );
        functions.function(add_type(
            &mut types_section,
            canon.params.clone(),
            canon.results.clone(),
        ));
        code.function(&FuncGen::wrapper(&ctx, &mut data, f, &canon, n_imports + i as u32).finish());
        let export = if f.is_async {
            format!("[async-lift-stackful]{}", f.key)
        } else {
            f.key.clone()
        };
        exports.export(&export, ExportKind::Func, next_wrapper);
        next_wrapper += 1;
    }

    // cabi_realloc(old_ptr, old_size, align, new_size) -> ptr
    functions.function(add_type(
        &mut types_section,
        vec![ValType::I32; 4],
        vec![ValType::I32],
    ));
    exports.export("cabi_realloc", ExportKind::Func, realloc_idx);
    code.function(&realloc());
    // str_eq(a, b) -> bool
    functions.function(add_type(
        &mut types_section,
        vec![ValType::I32; 2],
        vec![ValType::I32],
    ));
    code.function(&str_eq());
    // `[dtor]` of every exported resource: nothing to clean up (the memory is a bump heap).
    for (i, (r, _)) in resources.exported.iter().enumerate() {
        functions.function(add_type(&mut types_section, vec![ValType::I32], vec![]));
        let mut dtor = WasmFunc::new([]);
        dtor.instruction(&I::End);
        code.function(&dtor);
        exports.export(
            &format!("{}#[dtor]{}", r.iface, r.name),
            ExportKind::Func,
            realloc_idx + 2 + i as u32,
        );
    }
    // Wait helpers (only when something may wait).
    if has_wait {
        functions.function(add_type(
            &mut types_section,
            vec![ValType::I32],
            vec![ValType::I32],
        ));
        code.function(&wait_handle(&ctx));
        functions.function(add_type(&mut types_section, vec![ValType::I32], vec![]));
        code.function(&wait_subtask(&ctx));
    }
    if has_ended {
        functions.function(add_type(
            &mut types_section,
            vec![ValType::I32],
            vec![ValType::I32],
        ));
        code.function(&ended_get());
        functions.function(add_type(&mut types_section, vec![ValType::I32; 2], vec![]));
        code.function(&ended_set(realloc_idx));
    }
    exports.export("memory", ExportKind::Memory, 0);

    let heap_start = align_to(data.here(), 16);
    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: u64::from(heap_start.div_ceil(1 << PAGE_SHIFT).max(1)),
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
        &ConstExpr::i32_const(heap_start as i32),
    );
    // global 1: address of the `ended` table (allocated on first use)
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(0),
    );
    let mut data_section = DataSection::new();
    if !data.bytes.is_empty() {
        data_section.active(
            0,
            &ConstExpr::i32_const(DATA_START as i32),
            data.bytes.iter().copied(),
        );
    }

    let mut module = Module::new();
    module
        .section(&types_section)
        .section(&import_section)
        .section(&functions)
        .section(&memories)
        .section(&globals)
        .section(&exports)
        .section(&code);
    if !data.bytes.is_empty() {
        module.section(&data_section);
    }
    module.finish()
}

/// Module-wide facts the function generators need.
struct Ctx<'a> {
    /// Core function index of each import (`None` for unsupported ones).
    import_funcs: &'a [Option<u32>],
    imports: &'a [FuncDecl],
    realloc: u32,
    str_eq: u32,
    /// `wait_handle(handle) -> payload`: blocks until the pending operation of a stream or
    /// future end finished; `wait_subtask(subtask)`: until an async call returned.
    wait_handle_idx: u32,
    wait_subtask_idx: u32,
    /// `ended_get(handle) -> bool` / `ended_set(handle, bool)`: see [`ended_get`].
    ended_get_idx: u32,
    ended_set_idx: u32,
    /// Address of 8 bytes that `waitable-set.wait` writes its event to. Shared by all tasks
    /// of the instance: the event is read right after the wait returns, with no suspension
    /// point in between.
    scratch: u32,
    /// The resource intrinsics by resource key.
    res: &'a HashMap<String, ResFns>,
    intrinsics: Intrinsics<'a>,
    intr_fns: &'a HashMap<Intr, u32>,
}

impl Ctx<'_> {
    /// Core function index of a canonical built-in (recorded in the dry run).
    fn intr(&self, i: Intr) -> u32 {
        match self.intrinsics {
            Intrinsics::Record(rec) => {
                rec.borrow_mut().insert(i);
                0
            }
            Intrinsics::Final(_) => *self
                .intr_fns
                .get(&i)
                .unwrap_or_else(|| panic!("built-in {i:?} was not collected")),
        }
    }

    /// Records (in the dry run) that something may wait: the wait helpers and the
    /// built-ins they use are needed.
    fn need_wait(&self) {
        if let Intrinsics::Record(rec) = self.intrinsics {
            rec.borrow_mut().extend([
                Intr::SetNew,
                Intr::SetWait,
                Intr::SetDrop,
                Intr::Join,
                Intr::SubtaskDrop,
            ]);
        }
    }

    fn ended_get(&self) -> u32 {
        self.need_ended();
        self.ended_get_idx
    }

    fn ended_set(&self) -> u32 {
        self.need_ended();
        self.ended_set_idx
    }

    fn need_ended(&self) {
        if let Intrinsics::Record(rec) = self.intrinsics {
            rec.borrow_mut().insert(Intr::Ended);
        }
    }

    fn wait_handle(&self) -> u32 {
        self.need_wait();
        self.wait_handle_idx
    }

    fn wait_subtask(&self) -> u32 {
        self.need_wait();
        self.wait_subtask_idx
    }

    fn op(&self, op: Op, ty: &Ty) -> u32 {
        let key = ty.reader().expect("a stream or future end").key();
        self.intr(Intr::Op(op, key))
    }
}

/// Size of the `ended` table (handle indices below it are tracked).
const ENDED_SLOTS: i32 = 4096;

/// `ended_get(h) -> bool`. A stream or future end that was *notified* of the other end's
/// drop (or a future that completed) must not be read or written again: the runtime
/// traps. The runtime may report the last item together with the drop, so every
/// operation records that in a byte table indexed by handle (the first `ENDED_SLOTS`
/// handles), and later operations on the handle report "dropped" without calling the
/// runtime. Entries are cleared when the handle is created or closed, the only ways an
/// index can be reused (an ended handle cannot be passed on: lifting it traps).
fn ended_get() -> WasmFunc {
    let mut f = WasmFunc::new([]);
    let ins = [
        // untracked or no table yet: not ended
        I::LocalGet(0),
        I::I32Const(ENDED_SLOTS),
        I::I32GeU,
        I::GlobalGet(1),
        I::I32Eqz,
        I::I32Or,
        I::If(BlockType::Result(ValType::I32)),
        I::I32Const(0),
        I::Else,
        I::GlobalGet(1),
        I::LocalGet(0),
        I::I32Add,
        I::I32Load8U(mem(0, 0)),
        I::End,
        I::End,
    ];
    for i in &ins {
        f.instruction(i);
    }
    f
}

/// `ended_set(h, v)`, see [`ended_get`]; the table is allocated on first use.
fn ended_set(realloc: u32) -> WasmFunc {
    let mut f = WasmFunc::new([]);
    let ins = [
        I::LocalGet(0),
        I::I32Const(ENDED_SLOTS),
        I::I32GeU,
        I::If(BlockType::Empty),
        I::Return,
        I::End,
        I::GlobalGet(1),
        I::I32Eqz,
        I::If(BlockType::Empty),
        I::LocalGet(1),
        I::I32Eqz,
        I::If(BlockType::Empty),
        I::Return,
        I::End,
        I::I32Const(0),
        I::I32Const(0),
        I::I32Const(1),
        I::I32Const(ENDED_SLOTS),
        I::Call(realloc),
        I::GlobalSet(1),
        I::End,
        I::GlobalGet(1),
        I::LocalGet(0),
        I::I32Add,
        I::LocalGet(1),
        I::I32Store8(mem(0, 0)),
        I::End,
    ];
    for i in &ins {
        f.instruction(i);
    }
    f
}

/// `wait_handle(h) -> payload`: waits (in a fresh waitable set, so concurrent tasks cannot
/// take each other's events) for the pending read or write on `h`, returns its result.
fn wait_handle(ctx: &Ctx) -> WasmFunc {
    // param 0 h; local 1 set
    let mut f = WasmFunc::new([(1, ValType::I32)]);
    let ins = [
        I::Call(ctx.intr(Intr::SetNew)),
        I::LocalSet(1),
        I::LocalGet(0),
        I::LocalGet(1),
        I::Call(ctx.intr(Intr::Join)),
        I::LocalGet(1),
        I::I32Const(ctx.scratch as i32),
        I::Call(ctx.intr(Intr::SetWait)),
        I::Drop,
        I::LocalGet(0),
        I::I32Const(0),
        I::Call(ctx.intr(Intr::Join)),
        I::LocalGet(1),
        I::Call(ctx.intr(Intr::SetDrop)),
        I::I32Const(ctx.scratch as i32),
        I::I32Load(mem(4, 2)),
        I::End,
    ];
    for i in &ins {
        f.instruction(i);
    }
    f
}

/// `wait_subtask(h)`: waits until the async-lowered call `h` returned, then drops it.
fn wait_subtask(ctx: &Ctx) -> WasmFunc {
    // param 0 h; local 1 set
    let mut f = WasmFunc::new([(1, ValType::I32)]);
    let ins = [
        I::Loop(BlockType::Empty),
        I::Call(ctx.intr(Intr::SetNew)),
        I::LocalSet(1),
        I::LocalGet(0),
        I::LocalGet(1),
        I::Call(ctx.intr(Intr::Join)),
        I::LocalGet(1),
        I::I32Const(ctx.scratch as i32),
        I::Call(ctx.intr(Intr::SetWait)),
        I::Drop,
        I::LocalGet(0),
        I::I32Const(0),
        I::Call(ctx.intr(Intr::Join)),
        I::LocalGet(1),
        I::Call(ctx.intr(Intr::SetDrop)),
        // the event carries the subtask state: STARTING 0, STARTED 1, RETURNED 2, ...
        I::I32Const(ctx.scratch as i32),
        I::I32Load(mem(4, 2)),
        I::I32Const(SUBTASK_RETURNED),
        I::I32LtU,
        I::BrIf(0),
        I::End,
        I::LocalGet(0),
        I::Call(ctx.intr(Intr::SubtaskDrop)),
        I::End,
    ];
    for i in &ins {
        f.instruction(i);
    }
    f
}

/// Core function indices of a resource's intrinsics (`new` / `rep` only for exported ones).
struct ResFns {
    exported: bool,
    drop: u32,
    new: u32,
    rep: u32,
}

/// How a scalar is accessed in memory.
#[derive(Clone, Copy)]
enum Access {
    U8,
    S8,
    U16,
    S16,
    I32,
    I64,
    F32,
    F64,
}

fn access(ty: &Ty) -> Access {
    match ty {
        Ty::Bool | Ty::U8 => Access::U8,
        Ty::S8 => Access::S8,
        Ty::U16 => Access::U16,
        Ty::S16 => Access::S16,
        Ty::S64 | Ty::U64 => Access::I64,
        Ty::F32 => Access::F32,
        Ty::F64 => Access::F64,
        // enums and flags by their size, everything else 32 bits
        _ => match ty.size_align().0 {
            1 => Access::U8,
            2 => Access::U16,
            _ => Access::I32,
        },
    }
}

fn mem(offset: u32, align: u32) -> MemArg {
    MemArg {
        offset: u64::from(offset),
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

/// Instruction sequence builder for one wasm function.
struct FuncGen<'a> {
    ctx: &'a Ctx<'a>,
    data: &'a mut Data,
    ins: Vec<I<'static>>,
    /// Types of the non-parameter locals (IR locals first, then temporaries).
    locals: Vec<ValType>,
    n_params: u32,
    /// The IR function being compiled (None for wrappers).
    func: Option<&'a Function>,
    /// Whether the function returns a value (for the trailing `unreachable`).
    has_result: bool,
    /// `(parameter, [resource-drop] function)` of the borrowed handles of imported
    /// resources this function receives; they must be dropped before it returns.
    borrow_drops: Vec<(u32, u32)>,
    /// Index of the function in the module's `funcs` (names its `task.return`).
    index: usize,
    /// The body is an async export (results go through `task.return`).
    is_async: bool,
    /// Async function without result: local that is 1 once `task.return` was called, so
    /// that falling off the end returns implicitly only if it did not return yet.
    returned: Option<u32>,
    /// Enclosing loops: instruction indices of their `break` and `continue` blocks.
    loops: Vec<(usize, usize)>,
}

impl<'a> FuncGen<'a> {
    fn body(ctx: &'a Ctx<'a>, data: &'a mut Data, func: &'a Function, index: usize) -> Self {
        let mut g = FuncGen {
            ctx,
            data,
            ins: Vec::new(),
            locals: func.locals.iter().map(val_type).collect(),
            n_params: func.sig.params.len() as u32,
            func: Some(func),
            has_result: !func.is_async && func.sig.result.is_some(),
            index,
            is_async: func.is_async,
            returned: None,
            loops: Vec::new(),
            borrow_drops: func
                .sig
                .params
                .iter()
                .enumerate()
                .filter_map(|(i, (_, t))| match t {
                    Ty::Borrow(r) => {
                        let f = &ctx.res[&r.key];
                        (!f.exported).then_some((i as u32, f.drop))
                    }
                    _ => None,
                })
                .collect(),
        };
        // Variables of memory types start as a zeroed value.
        for (i, t) in func.locals.iter().enumerate() {
            if !t.is_scalar() {
                g.alloc(t);
                g.ins.push(I::LocalSet(g.n_params + i as u32));
            }
        }
        if func.is_async && func.sig.result.is_none() {
            g.returned = Some(g.temp(ValType::I32));
        }
        g.stmts(&func.body);
        if func.is_async {
            // falling off the end of a function without result returns implicitly
            if let Some(flag) = g.returned {
                g.ins
                    .extend([I::LocalGet(flag), I::I32Eqz, I::If(BlockType::Empty)]);
                g.task_return(None);
                g.i(I::End);
            }
        } else if !g.has_result {
            g.drop_borrows();
        }
        g
    }

    /// `task.return`: hands the result to the caller; the function keeps running.
    fn task_return(&mut self, value: Option<&Expr>) {
        let saved = value.map(|v| {
            self.expr(v);
            let t = self.temp(val_type(&v.ty));
            self.i(I::LocalSet(t));
            t
        });
        self.drop_borrows();
        if let Some(flag) = self.returned {
            self.ins.extend([I::I32Const(1), I::LocalSet(flag)]);
        }
        if let (Some(v), Some(t)) = (value, saved) {
            let spilled = canon_sig(std::slice::from_ref(&v.ty), None, true).indirect_params;
            if spilled || v.ty.is_scalar() {
                self.i(I::LocalGet(t));
            } else {
                self.load_flat(&v.ty, t, 0);
            }
        }
        let idx = self.ctx.intr(Intr::TaskReturn(self.index));
        self.i(I::Call(idx));
    }

    /// Relative branch depth to the block opened at instruction index `target`.
    fn rel(&self, target: usize) -> u32 {
        let mut open = 0i32;
        for i in &self.ins[target..] {
            match i {
                I::Block(_) | I::Loop(_) | I::If(_) => open += 1,
                I::End => open -= 1,
                _ => {}
            }
        }
        (open - 1) as u32
    }

    /// Drops the borrowed handles of imported resources (before a return).
    fn drop_borrows(&mut self) {
        for (param, drop) in self.borrow_drops.clone() {
            self.ins.extend([I::LocalGet(param), I::Call(drop)]);
        }
    }

    /// Exported function with the canonical signature `canon`, calling internal
    /// function `target`: lifts the parameters and lowers the result.
    fn wrapper(
        ctx: &'a Ctx<'a>,
        data: &'a mut Data,
        func: &'a Function,
        canon: &crate::types::CoreSig,
        target: u32,
    ) -> Self {
        let mut g = FuncGen {
            ctx,
            data,
            ins: Vec::new(),
            locals: Vec::new(),
            n_params: canon.params.len() as u32,
            func: None,
            has_result: false,
            borrow_drops: Vec::new(),
            index: 0,
            is_async: false,
            returned: None,
            loops: Vec::new(),
        };
        let tys = param_tys(&func.sig);
        if canon.indirect_params {
            // local 0 points at the parameters laid out like a record
            let layout = record_layout(&tys);
            for (t, off) in tys.iter().zip(&layout.offsets) {
                g.load_val(t, 0, *off);
            }
        } else {
            let mut pos = 0u32;
            for t in &tys {
                let flat = t.flat();
                if t.is_scalar() {
                    g.ins.push(I::LocalGet(pos));
                } else {
                    let slots: Vec<(u32, ValType)> = flat
                        .iter()
                        .enumerate()
                        .map(|(k, v)| (pos + k as u32, *v))
                        .collect();
                    let p = g.temp(ValType::I32);
                    g.alloc(t);
                    g.ins.push(I::LocalSet(p));
                    g.store_flat(t, &slots, &mut 0, p, 0);
                    g.ins.push(I::LocalGet(p));
                }
                pos += flat.len() as u32;
            }
        }
        g.ins.push(I::Call(target));
        if let Some(t) = &func.sig.result
            && !func.is_async
            && !t.is_scalar()
            && !canon.retptr
        {
            // flat result in memory: load it back as flat values
            let p = g.temp(ValType::I32);
            g.ins.push(I::LocalSet(p));
            g.load_flat(t, p, 0);
        }
        g
    }

    fn finish(mut self) -> WasmFunc {
        if self.func.is_some() && self.has_result {
            // The checker proved every path returns; this keeps the body valid.
            self.ins.push(I::Unreachable);
        }
        self.ins.push(I::End);
        let mut f = WasmFunc::new(self.locals.iter().map(|t| (1, *t)));
        for i in &self.ins {
            f.instruction(i);
        }
        f
    }

    // ---- helpers ----

    fn temp(&mut self, ty: ValType) -> u32 {
        self.locals.push(ty);
        self.n_params + self.locals.len() as u32 - 1
    }

    fn i(&mut self, i: I<'static>) {
        self.ins.push(i);
    }

    fn local_of(&self, id: LocalId) -> u32 {
        self.n_params + id.0
    }

    /// Pushes the address of freshly allocated memory for a value of type `ty`.
    fn alloc(&mut self, ty: &Ty) {
        let (size, align) = ty.size_align();
        self.alloc_bytes(size, align);
    }

    fn alloc_bytes(&mut self, size: u32, align: u32) {
        self.ins.extend([
            I::I32Const(0),
            I::I32Const(0),
            I::I32Const(align as i32),
            I::I32Const(size as i32),
            I::Call(self.ctx.realloc),
        ]);
    }

    /// `[addr] -> [value]`.
    fn load_scalar(&mut self, ty: &Ty, off: u32) {
        let ins = match access(ty) {
            Access::U8 => I::I32Load8U(mem(off, 0)),
            Access::S8 => I::I32Load8S(mem(off, 0)),
            Access::U16 => I::I32Load16U(mem(off, 1)),
            Access::S16 => I::I32Load16S(mem(off, 1)),
            Access::I32 => I::I32Load(mem(off, 2)),
            Access::I64 => I::I64Load(mem(off, 3)),
            Access::F32 => I::F32Load(mem(off, 2)),
            Access::F64 => I::F64Load(mem(off, 3)),
        };
        self.ins.push(ins);
    }

    /// `[addr, value] -> []`.
    fn store_scalar(&mut self, ty: &Ty, off: u32) {
        let ins = match access(ty) {
            Access::U8 | Access::S8 => I::I32Store8(mem(off, 0)),
            Access::U16 | Access::S16 => I::I32Store16(mem(off, 1)),
            Access::I32 => I::I32Store(mem(off, 2)),
            Access::I64 => I::I64Store(mem(off, 3)),
            Access::F32 => I::F32Store(mem(off, 2)),
            Access::F64 => I::F64Store(mem(off, 3)),
        };
        self.ins.push(ins);
    }

    /// Pushes the internal value of type `ty` stored at `addr + off`.
    fn load_val(&mut self, ty: &Ty, addr: u32, off: u32) {
        self.ins.push(I::LocalGet(addr));
        if ty.is_scalar() {
            self.load_scalar(ty, off);
        } else if off != 0 {
            self.ins.extend([I::I32Const(off as i32), I::I32Add]);
        }
    }

    /// Stores the internal value pushed by `value` at `addr + off`.
    fn store_val(&mut self, ty: &Ty, addr: u32, off: u32, value: impl FnOnce(&mut Self)) {
        self.ins.push(I::LocalGet(addr));
        if ty.is_scalar() {
            value(self);
            self.store_scalar(ty, off);
        } else {
            if off != 0 {
                self.ins.extend([I::I32Const(off as i32), I::I32Add]);
            }
            value(self);
            self.ins.extend([
                I::I32Const(ty.size_align().0 as i32),
                I::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                },
            ]);
        }
    }

    /// Builds a `(ptr, len)` cell from two locals and pushes its address.
    fn make_cell(&mut self, ptr: u32, len: u32) {
        let c = self.temp(ValType::I32);
        self.alloc_bytes(8, 4);
        self.ins.push(I::LocalSet(c));
        self.ins
            .extend([I::LocalGet(c), I::LocalGet(ptr), I::I32Store(mem(0, 2))]);
        self.ins
            .extend([I::LocalGet(c), I::LocalGet(len), I::I32Store(mem(4, 2))]);
        self.ins.push(I::LocalGet(c));
    }

    // ---- canonical ABI: flat <-> memory ----

    /// Pushes the flattened form of the value stored at `base + off`.
    fn load_flat(&mut self, ty: &Ty, base: u32, off: u32) {
        if ty.is_scalar() {
            self.load_val(ty, base, off);
        } else if matches!(ty, Ty::String | Ty::List(_)) {
            self.ins.extend([
                I::LocalGet(base),
                I::I32Load(mem(off, 2)),
                I::LocalGet(base),
                I::I32Load(mem(off + 4, 2)),
            ]);
        } else if let Some(layout) = ty.record_layout() {
            for (f, o) in ty.fields().unwrap().iter().zip(&layout.offsets) {
                self.load_flat(f, base, off + o);
            }
        } else {
            self.load_flat_variant(ty, base, off);
        }
    }

    fn load_flat_variant(&mut self, ty: &Ty, base: u32, off: u32) {
        let layout = ty.variant_layout().unwrap();
        let flat = ty.variant_flat().unwrap();
        let joined = &flat[1..];
        let disc = self.temp(ValType::I32);
        self.load_disc(base, off, layout.disc_size);
        self.ins.push(I::LocalSet(disc));
        // slots are reset in case this runs in a loop
        let slots: Vec<u32> = joined.iter().map(|v| self.temp(*v)).collect();
        for (slot, v) in slots.iter().zip(joined) {
            self.ins.push(zero(*v));
            self.ins.push(I::LocalSet(*slot));
        }
        for (i, (_, payload)) in ty.cases().unwrap().iter().enumerate() {
            let Some(t) = payload else { continue };
            self.ins.extend([
                I::LocalGet(disc),
                I::I32Const(i as i32),
                I::I32Eq,
                I::If(BlockType::Empty),
            ]);
            self.load_flat(t, base, off + layout.payload_offset);
            // the stack holds the payload's flat values; join them into the slots
            for (k, have) in t.flat().iter().enumerate().rev() {
                self.coerce_to_join(*have, joined[k]);
                self.ins.push(I::LocalSet(slots[k]));
            }
            self.ins.push(I::End);
        }
        self.ins.push(I::LocalGet(disc));
        for s in slots {
            self.ins.push(I::LocalGet(s));
        }
    }

    fn load_disc(&mut self, base: u32, off: u32, size: u32) {
        self.ins.push(I::LocalGet(base));
        self.ins.push(match size {
            1 => I::I32Load8U(mem(off, 0)),
            2 => I::I32Load16U(mem(off, 1)),
            _ => I::I32Load(mem(off, 2)),
        });
    }

    /// Converts the top of the stack from the payload flat type `have` to the joined `want`.
    fn coerce_to_join(&mut self, have: ValType, want: ValType) {
        match (have, want) {
            (ValType::F32, ValType::I32) => self.ins.push(I::I32ReinterpretF32),
            (ValType::I32, ValType::I64) => self.ins.push(I::I64ExtendI32U),
            (ValType::F32, ValType::I64) => {
                self.ins.extend([I::I32ReinterpretF32, I::I64ExtendI32U]);
            }
            (ValType::F64, ValType::I64) => self.ins.push(I::I64ReinterpretF64),
            _ => debug_assert_eq!(have, want),
        }
    }

    /// Converts the top of the stack from the joined type `have` to the payload type `want`.
    fn coerce_from_join(&mut self, have: ValType, want: ValType) {
        match (have, want) {
            (ValType::I32, ValType::F32) => self.ins.push(I::F32ReinterpretI32),
            (ValType::I64, ValType::I32) => self.ins.push(I::I32WrapI64),
            (ValType::I64, ValType::F32) => {
                self.ins.extend([I::I32WrapI64, I::F32ReinterpretI32]);
            }
            (ValType::I64, ValType::F64) => self.ins.push(I::F64ReinterpretI64),
            _ => debug_assert_eq!(have, want),
        }
    }

    /// Stores the value whose flat form is held by `slots[*pos..]` at `base + off`.
    fn store_flat(
        &mut self,
        ty: &Ty,
        slots: &[(u32, ValType)],
        pos: &mut usize,
        base: u32,
        off: u32,
    ) {
        if ty.is_scalar() {
            self.ins.push(I::LocalGet(base));
            self.ins.push(I::LocalGet(slots[*pos].0));
            self.store_scalar(ty, off);
            *pos += 1;
        } else if matches!(ty, Ty::String | Ty::List(_)) {
            for k in 0..2 {
                self.ins.push(I::LocalGet(base));
                self.ins.push(I::LocalGet(slots[*pos + k].0));
                self.ins.push(I::I32Store(mem(off + 4 * k as u32, 2)));
            }
            *pos += 2;
        } else if let Some(layout) = ty.record_layout() {
            for (f, o) in ty.fields().unwrap().iter().zip(&layout.offsets) {
                self.store_flat(f, slots, pos, base, off + o);
            }
        } else {
            let layout = ty.variant_layout().unwrap();
            let flat = ty.variant_flat().unwrap();
            let joined = &flat[1..];
            let disc = slots[*pos].0;
            *pos += 1;
            let jslots = &slots[*pos..*pos + joined.len()];
            *pos += joined.len();
            self.ins.push(I::LocalGet(base));
            self.ins.push(I::LocalGet(disc));
            self.ins.push(match layout.disc_size {
                1 => I::I32Store8(mem(off, 0)),
                2 => I::I32Store16(mem(off, 1)),
                _ => I::I32Store(mem(off, 2)),
            });
            for (i, (_, payload)) in ty.cases().unwrap().iter().enumerate() {
                let Some(t) = payload else { continue };
                self.ins.extend([
                    I::LocalGet(disc),
                    I::I32Const(i as i32),
                    I::I32Eq,
                    I::If(BlockType::Empty),
                ]);
                let mut vslots = Vec::new();
                for (k, want) in t.flat().into_iter().enumerate() {
                    let tmp = self.temp(want);
                    self.ins.push(I::LocalGet(jslots[k].0));
                    self.coerce_from_join(joined[k], want);
                    self.ins.push(I::LocalSet(tmp));
                    vslots.push((tmp, want));
                }
                self.store_flat(t, &vslots, &mut 0, base, off + layout.payload_offset);
                self.ins.push(I::End);
            }
        }
    }

    // ---- statements ----

    fn stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Set(id, value) => {
                self.expr(value);
                let idx = self.local_of(*id);
                self.i(I::LocalSet(idx));
            }
            StmtKind::Return(value) if self.is_async => {
                self.task_return(value.as_ref());
                self.i(I::Return);
            }
            StmtKind::TaskReturn(value) => self.task_return(value.as_ref()),
            StmtKind::Discard(e) => {
                self.expr(e);
                self.i(I::Drop);
            }
            StmtKind::Break | StmtKind::Continue => {
                let (brk, cont) = *self.loops.last().expect("typeck checked the loop");
                let d = self.rel(if matches!(s.kind, StmtKind::Break) {
                    brk
                } else {
                    cont
                });
                self.i(I::Br(d));
            }
            StmtKind::HandleNew { ty, read, write } => {
                let t = self.temp(ValType::I64);
                let new = self.ctx.op(Op::New, ty);
                self.i(I::Call(new));
                self.i(I::LocalSet(t));
                // the packed result: readable end in the low half, writable in the high
                let (r, w) = (self.local_of(*read), self.local_of(*write));
                self.ins.extend([
                    I::LocalGet(t),
                    I::I32WrapI64,
                    I::LocalSet(r),
                    I::LocalGet(t),
                    I::I64Const(32),
                    I::I64ShrU,
                    I::I32WrapI64,
                    I::LocalSet(w),
                ]);
                // the indices may be reused: forget what was known about them
                let set = self.ctx.ended_set();
                self.ins.extend([
                    I::LocalGet(r),
                    I::I32Const(0),
                    I::Call(set),
                    I::LocalGet(w),
                    I::I32Const(0),
                    I::Call(set),
                ]);
            }
            StmtKind::FutureWrite { future, value } => {
                let h = self.temp(ValType::I32);
                self.expr(future);
                self.i(I::LocalSet(h));
                let ptr = value.as_ref().map(|v| self.item_ptr(v));
                let r = self.copy_start(Op::Write, &future.ty, h, ptr);
                self.copy_finish(r, h, &future.ty);
            }
            StmtKind::Close(h) => {
                let t = self.temp(ValType::I32);
                self.expr(h);
                self.i(I::LocalSet(t));
                let op = match h.ty {
                    Ty::Stream(_) | Ty::Future(_) => Op::DropReadable,
                    _ => Op::DropWritable,
                };
                let f = self.ctx.op(op, &h.ty);
                self.ins.push(I::LocalGet(t));
                self.i(I::Call(f));
                let set = self.ctx.ended_set();
                self.ins
                    .extend([I::LocalGet(t), I::I32Const(0), I::Call(set)]);
            }
            StmtKind::StreamForEach { var, stream, body } => {
                self.stream_for_each(*var, stream, body)
            }
            StmtKind::Select(branches) => self.select(branches),
            StmtKind::Return(value) => {
                if let Some(v) = value {
                    self.expr(v);
                }
                if !self.borrow_drops.is_empty() {
                    let saved = value.as_ref().map(|v| self.temp(val_type(&v.ty)));
                    if let Some(t) = saved {
                        self.i(I::LocalSet(t));
                    }
                    self.drop_borrows();
                    if let Some(t) = saved {
                        self.i(I::LocalGet(t));
                    }
                }
                self.i(I::Return);
            }
            StmtKind::ResourceDrop(handle) => {
                self.expr(handle);
                let Ty::Resource(r) = &handle.ty else {
                    unreachable!("typeck checked the handle")
                };
                let drop = self.ctx.res[&r.key].drop;
                self.i(I::Call(drop));
            }
            StmtKind::SetState { handle, value } => {
                let (h, a) = (self.temp(ValType::I32), self.temp(ValType::I32));
                self.expr(handle);
                self.i(I::LocalSet(h));
                self.expr(value);
                self.box_value(&value.ty);
                self.i(I::LocalSet(a));
                self.ins
                    .extend([I::LocalGet(h), I::LocalGet(a), I::I32Store(mem(0, 2))]);
            }
            StmtKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.expr(cond);
                self.i(I::If(BlockType::Empty));
                self.stmts(then);
                if !otherwise.is_empty() {
                    self.i(I::Else);
                    self.stmts(otherwise);
                }
                self.i(I::End);
            }
            StmtKind::While { cond, body } => {
                // block $break { loop { br_if $break (!cond); block $continue { body }; br 0 } }
                self.i(I::Block(BlockType::Empty));
                let brk = self.ins.len() - 1;
                self.i(I::Loop(BlockType::Empty));
                self.expr(cond);
                self.i(I::I32Eqz);
                self.i(I::BrIf(1));
                self.loop_body(brk, body);
                self.i(I::Br(0));
                self.i(I::End);
                self.i(I::End);
            }
            StmtKind::Expr(call) => self.call(call),
            StmtKind::Trap => self.i(I::Unreachable),
            StmtKind::ForEach { var, list, body } => {
                let Ty::List(elem) = &list.ty else {
                    unreachable!("typeck checked the list type")
                };
                let size = elem.size_align().0;
                let l = self.temp(ValType::I32);
                let idx = self.temp(ValType::I32);
                self.expr(list);
                self.i(I::LocalSet(l));
                self.i(I::I32Const(0));
                self.i(I::LocalSet(idx));
                self.i(I::Block(BlockType::Empty));
                let brk = self.ins.len() - 1;
                self.i(I::Loop(BlockType::Empty));
                self.ins.extend([
                    I::LocalGet(idx),
                    I::LocalGet(l),
                    I::I32Load(mem(4, 2)),
                    I::I32GeU,
                    I::BrIf(1),
                ]);
                self.elem_addr(l, idx, size);
                if elem.is_scalar() {
                    self.load_scalar(elem, 0);
                }
                let v = self.local_of(*var);
                self.i(I::LocalSet(v));
                self.loop_body(brk, body);
                self.ins.extend([
                    I::LocalGet(idx),
                    I::I32Const(1),
                    I::I32Add,
                    I::LocalSet(idx),
                    I::Br(0),
                    I::End,
                    I::End,
                ]);
            }
            StmtKind::Match { value, cases, .. } => self.match_stmt(value, cases),
        }
    }

    /// A `block $continue { body }` inside the loop whose `break` block is `brk`.
    fn loop_body(&mut self, brk: usize, body: &[Stmt]) {
        self.i(I::Block(BlockType::Empty));
        let cont = self.ins.len() - 1;
        self.loops.push((brk, cont));
        self.stmts(body);
        self.loops.pop();
        self.i(I::End);
    }

    // ---- streams and futures ----

    /// Evaluates a stream/future item and returns a local holding the address of its
    /// canonical memory form (memory values already are one; scalars are stored first).
    fn item_ptr(&mut self, v: &Expr) -> u32 {
        let p = self.temp(ValType::I32);
        if v.ty.is_scalar() {
            self.alloc(&v.ty);
            self.i(I::LocalSet(p));
            self.i(I::LocalGet(p));
            self.expr(v);
            self.store_scalar(&v.ty, 0);
        } else {
            self.expr(v);
            self.i(I::LocalSet(p));
        }
        p
    }

    /// Starts an async-lowered `read` / `write` of one item on handle `h` (`buf`: address
    /// of the item, none for unit payloads); the result (`BLOCKED` or the progress and
    /// status) is in the returned local.
    fn copy_start(&mut self, op: Op, ty: &Ty, h: u32, buf: Option<u32>) -> u32 {
        let r = self.temp(ValType::I32);
        // an end that was told the other end is gone is not touched again (see `ended_get`)
        self.i(I::LocalGet(h));
        let ended = self.ctx.ended_get();
        self.ins.extend([
            I::Call(ended),
            I::If(BlockType::Empty),
            I::I32Const(1),
            I::LocalSet(r),
        ]);
        self.i(I::Else);
        self.i(I::LocalGet(h));
        match buf {
            Some(b) => self.i(I::LocalGet(b)),
            None => self.i(I::I32Const(0)),
        }
        if matches!(ty, Ty::Stream(_) | Ty::StreamWriter(_)) {
            self.i(I::I32Const(1));
        }
        let f = self.ctx.op(op, ty);
        self.i(I::Call(f));
        self.i(I::LocalSet(r));
        self.i(I::End);
        r
    }

    /// Records that `h` must not be used again if the finished operation `r` says so: the
    /// other end was dropped, or `future` is a future (which completes only once).
    fn note_done(&mut self, r: u32, h: u32, future: bool) {
        if !future {
            self.ins.extend([
                I::LocalGet(r),
                I::I32Const(0xf),
                I::I32And,
                I::I32Const(1),
                I::I32Eq,
                I::If(BlockType::Empty),
            ]);
        }
        let set = self.ctx.ended_set();
        self.ins
            .extend([I::LocalGet(h), I::I32Const(1), I::Call(set)]);
        if !future {
            self.i(I::End);
        }
    }

    /// If the operation started by [`Self::copy_start`] is `BLOCKED`, waits for it and
    /// replaces the result in `r`.
    fn copy_finish(&mut self, r: u32, h: u32, ty: &Ty) {
        self.ins.extend([
            I::LocalGet(r),
            I::I32Const(BLOCKED),
            I::I32Eq,
            I::If(BlockType::Empty),
        ]);
        self.i(I::LocalGet(h));
        let w = self.ctx.wait_handle();
        self.ins.extend([I::Call(w), I::LocalSet(r), I::End]);
        self.note_done(r, h, matches!(ty, Ty::Future(_) | Ty::FutureWriter(_)));
    }

    /// Pushes whether the finished operation `r` transferred an item: it completed (a
    /// future reports no progress) or moved at least one item before the other end dropped.
    fn transferred(&mut self, r: u32) {
        self.ins.extend([
            I::LocalGet(r),
            I::I32Const(0xf),
            I::I32And,
            I::I32Eqz,
            I::LocalGet(r),
            I::I32Const(4),
            I::I32ShrU,
            I::I32Const(0),
            I::I32Ne,
            I::I32Or,
        ]);
    }

    /// `cm_stream_read` / `cm_future_read`: `option<T>` (`bool` for unit payloads).
    fn read_item(&mut self, handle: &Expr, result: &Ty) {
        let h = self.temp(ValType::I32);
        self.expr(handle);
        self.i(I::LocalSet(h));
        if handle.ty.payload().is_some() {
            let layout = result.variant_layout().expect("an option");
            let (opt, buf) = (self.temp(ValType::I32), self.temp(ValType::I32));
            self.alloc(result);
            self.i(I::LocalSet(opt));
            self.ins.extend([
                I::LocalGet(opt),
                I::I32Const(layout.payload_offset as i32),
                I::I32Add,
                I::LocalSet(buf),
            ]);
            let r = self.copy_start(Op::Read, &handle.ty, h, Some(buf));
            self.copy_finish(r, h, &handle.ty);
            self.i(I::LocalGet(opt));
            self.transferred(r);
            self.i(I::I32Store8(mem(0, 0)));
            self.i(I::LocalGet(opt));
        } else {
            let r = self.copy_start(Op::Read, &handle.ty, h, None);
            self.copy_finish(r, h, &handle.ty);
            self.transferred(r);
        }
    }

    /// `cm_stream_write`: `bool`, false if the reader was dropped.
    fn write_item(&mut self, stream: &Expr, value: Option<&Expr>) {
        let h = self.temp(ValType::I32);
        self.expr(stream);
        self.i(I::LocalSet(h));
        let ptr = value.map(|v| self.item_ptr(v));
        let r = self.copy_start(Op::Write, &stream.ty, h, ptr);
        self.copy_finish(r, h, &stream.ty);
        self.transferred(r);
    }

    /// Allocates the buffer a stream item is read into (an item of a scalar type is
    /// loaded right away, so one buffer serves all reads).
    fn read_buffer(&mut self, payload: Option<&Ty>) -> Option<u32> {
        let ty = payload?;
        let b = self.temp(ValType::I32);
        self.alloc(ty);
        self.i(I::LocalSet(b));
        Some(b)
    }

    /// Binds the item read into `buf` to the local of `var`.
    fn bind_item(&mut self, var: Option<LocalId>, payload: Option<&Ty>, buf: Option<u32>) {
        if let (Some(var), Some(t), Some(buf)) = (var, payload, buf) {
            self.i(I::LocalGet(buf));
            if t.is_scalar() {
                self.load_scalar(t, 0);
            }
            let v = self.local_of(var);
            self.i(I::LocalSet(v));
        }
    }

    fn stream_for_each(&mut self, var: Option<LocalId>, stream: &Expr, body: &[Stmt]) {
        let payload = stream.ty.payload().cloned();
        let h = self.temp(ValType::I32);
        self.expr(stream);
        self.i(I::LocalSet(h));
        let scalar = payload.as_ref().is_none_or(Ty::is_scalar);
        let mut buf = if scalar {
            self.read_buffer(payload.as_ref())
        } else {
            None
        };
        self.i(I::Block(BlockType::Empty));
        let brk = self.ins.len() - 1;
        self.i(I::Loop(BlockType::Empty));
        if !scalar {
            // items are kept by reference: a fresh buffer for each
            buf = self.read_buffer(payload.as_ref());
        }
        let r = self.copy_start(Op::Read, &stream.ty, h, buf);
        self.copy_finish(r, h, &stream.ty);
        self.transferred(r);
        self.i(I::I32Eqz);
        self.i(I::BrIf(1));
        self.bind_item(var, payload.as_ref(), buf);
        self.loop_body(brk, body);
        self.i(I::Br(0));
        self.i(I::End);
        self.i(I::End);
    }

    /// `cm_select`: see the block's documentation. Each branch keeps a read in flight on
    /// its stream; one waitable set per wait collects the completions.
    fn select(&mut self, branches: &[SelectBranch]) {
        struct Br {
            h: u32,
            pending: u32,
            buf: Option<u32>,
            payload: Option<Ty>,
        }
        let mut bs = Vec::new();
        for b in branches {
            let h = self.temp(ValType::I32);
            self.expr(&b.stream);
            self.i(I::LocalSet(h));
            let payload = b.stream.ty.payload().cloned();
            let scalar = payload.as_ref().is_none_or(Ty::is_scalar);
            let buf = if scalar {
                self.read_buffer(payload.as_ref())
            } else {
                None
            };
            let pending = self.temp(ValType::I32);
            bs.push(Br {
                h,
                pending,
                buf,
                payload,
            });
        }
        let ready = self.temp(ValType::I32);
        let tmp_r = self.temp(ValType::I32);
        self.i(I::Block(BlockType::Empty));
        let brk = self.ins.len() - 1;
        self.i(I::Loop(BlockType::Empty));
        let outer = self.ins.len() - 1;
        self.ins.extend([I::I32Const(-1), I::LocalSet(ready)]);

        // Phase 1: start a read on every idle stream; an immediate item is dispatched.
        self.i(I::Block(BlockType::Empty));
        let phase1 = self.ins.len() - 1;
        for (i, b) in bs.iter_mut().enumerate() {
            let scalar = b.payload.as_ref().is_none_or(Ty::is_scalar);
            self.ins.extend([
                I::LocalGet(b.h),
                I::If(BlockType::Empty),
                I::LocalGet(b.pending),
                I::I32Eqz,
                I::If(BlockType::Empty),
            ]);
            if !scalar {
                b.buf = self.read_buffer(b.payload.as_ref());
            }
            let r = self.copy_start(Op::Read, &branches[i].stream.ty, b.h, b.buf);
            self.ins.extend([
                I::LocalGet(r),
                I::I32Const(BLOCKED),
                I::I32Eq,
                I::If(BlockType::Empty),
                I::I32Const(1),
                I::LocalSet(b.pending),
                I::Else,
            ]);
            self.select_process(i, r, b.h, ready);
            self.i(I::LocalGet(ready));
            self.i(I::I32Const(-1));
            self.i(I::I32Ne);
            self.i(I::If(BlockType::Empty));
            let d = self.rel(phase1);
            self.i(I::Br(d));
            self.i(I::End);
            self.ins.extend([I::End, I::End, I::End]);
        }
        self.i(I::End);

        // Phase 2: nothing ready yet; stop if every stream ended, else wait for one.
        self.ins.extend([
            I::LocalGet(ready),
            I::I32Const(-1),
            I::I32Eq,
            I::If(BlockType::Empty),
        ]);
        self.i(I::I32Const(0));
        for b in &bs {
            self.ins.extend([I::LocalGet(b.h), I::I32Or]);
        }
        self.i(I::I32Eqz);
        self.i(I::If(BlockType::Empty));
        let d = self.rel(brk);
        self.i(I::Br(d));
        self.i(I::End);
        self.ctx.need_wait();
        let set = self.temp(ValType::I32);
        let (set_new, join, wait, set_drop) = (
            self.ctx.intr(Intr::SetNew),
            self.ctx.intr(Intr::Join),
            self.ctx.intr(Intr::SetWait),
            self.ctx.intr(Intr::SetDrop),
        );
        self.ins.extend([I::Call(set_new), I::LocalSet(set)]);
        for b in &bs {
            self.ins.extend([
                I::LocalGet(b.pending),
                I::If(BlockType::Empty),
                I::LocalGet(b.h),
                I::LocalGet(set),
                I::Call(join),
                I::End,
            ]);
        }
        let scratch = self.ctx.scratch as i32;
        let (index, payload) = (self.temp(ValType::I32), self.temp(ValType::I32));
        self.ins.extend([
            I::LocalGet(set),
            I::I32Const(scratch),
            I::Call(wait),
            I::Drop,
            I::I32Const(scratch),
            I::I32Load(mem(0, 2)),
            I::LocalSet(index),
            I::I32Const(scratch),
            I::I32Load(mem(4, 2)),
            I::LocalSet(payload),
        ]);
        for b in &bs {
            self.ins.extend([
                I::LocalGet(b.pending),
                I::If(BlockType::Empty),
                I::LocalGet(b.h),
                I::I32Const(0),
                I::Call(join),
                I::End,
            ]);
        }
        self.ins.extend([I::LocalGet(set), I::Call(set_drop)]);
        for (i, b) in bs.iter().enumerate() {
            self.ins.extend([
                I::LocalGet(b.pending),
                I::LocalGet(b.h),
                I::LocalGet(index),
                I::I32Eq,
                I::I32And,
                I::If(BlockType::Empty),
                I::I32Const(0),
                I::LocalSet(b.pending),
                I::LocalGet(payload),
                I::LocalSet(tmp_r),
            ]);
            self.select_process(i, tmp_r, b.h, ready);
            self.i(I::End);
        }
        // a stream that only ended: look at the others again
        self.ins.extend([
            I::LocalGet(ready),
            I::I32Const(-1),
            I::I32Eq,
            I::If(BlockType::Empty),
        ]);
        let d = self.rel(outer);
        self.i(I::Br(d));
        self.ins.extend([I::End, I::End]);

        // Dispatch the ready branch.
        for (i, (b, br)) in branches.iter().zip(&bs).enumerate() {
            self.ins.extend([
                I::LocalGet(ready),
                I::I32Const(i as i32),
                I::I32Eq,
                I::If(BlockType::Empty),
            ]);
            self.bind_item(b.var, br.payload.as_ref(), br.buf);
            self.loop_body(brk, &b.body);
            self.i(I::End);
        }
        self.i(I::Br(0));
        self.i(I::End);
        self.i(I::End);

        // Leaving the select (break): cancel the reads still in flight.
        for (b, br) in branches.iter().zip(&bs) {
            self.ins
                .extend([I::LocalGet(br.pending), I::If(BlockType::Empty)]);
            self.i(I::LocalGet(br.h));
            let cancel = self.ctx.op(Op::CancelRead, &b.stream.ty);
            self.ins.extend([I::Call(cancel), I::Drop, I::End]);
        }
    }

    /// A select branch finished a read with result `r`: it is ready if it transferred an
    /// item, else its stream ended.
    fn select_process(&mut self, i: usize, r: u32, h: u32, ready: u32) {
        self.note_done(r, h, false);
        // a stream that reported the drop (possibly together with a last item) is done
        self.ins.extend([
            I::LocalGet(r),
            I::I32Const(0xf),
            I::I32And,
            I::I32Const(1),
            I::I32Eq,
            I::If(BlockType::Empty),
            I::I32Const(0),
            I::LocalSet(h),
            I::End,
        ]);
        self.transferred(r);
        self.i(I::If(BlockType::Empty));
        self.ins
            .extend([I::I32Const(i as i32), I::LocalSet(ready), I::End]);
    }

    /// Pushes `list.ptr + idx * size`.
    fn elem_addr(&mut self, list: u32, idx: u32, size: u32) {
        self.ins.extend([
            I::LocalGet(list),
            I::I32Load(mem(0, 2)),
            I::LocalGet(idx),
            I::I32Const(size as i32),
            I::I32Mul,
            I::I32Add,
        ]);
    }

    fn match_stmt(&mut self, value: &Expr, cases: &[MatchCase]) {
        let v = self.temp(ValType::I32);
        self.expr(value);
        self.i(I::LocalSet(v));
        let layout = value.ty.variant_layout();
        let disc = if let Some(l) = &layout {
            let d = self.temp(ValType::I32);
            self.load_disc(v, 0, l.disc_size);
            self.i(I::LocalSet(d));
            d
        } else {
            v // an enum is its discriminant
        };
        let payloads = value.ty.cases();
        for c in cases {
            self.ins.extend([
                I::LocalGet(disc),
                I::I32Const(c.index as i32),
                I::I32Eq,
                I::If(BlockType::Empty),
            ]);
            if let (Some(var), Some(cs), Some(l)) = (c.binding, &payloads, &layout) {
                let t = cs[c.index as usize]
                    .1
                    .as_ref()
                    .expect("typeck checked the payload");
                self.load_val(t, v, l.payload_offset);
                let slot = self.local_of(var);
                self.i(I::LocalSet(slot));
            }
            self.stmts(&c.body);
            self.i(I::End);
        }
    }

    // ---- calls ----

    /// Calls an import: lowers the arguments, lifts the result.
    fn call(&mut self, call: &Call) {
        let decl = &self.ctx.imports[call.import];
        let sig = decl
            .sig
            .as_ref()
            .expect("typeck rejects unsupported imports");
        let tys = param_tys(sig);
        let canon = if decl.is_async {
            async_lower_sig(&tys, sig.result.as_ref())
        } else {
            canon_sig(&tys, sig.result.as_ref(), true)
        };
        if canon.indirect_params {
            let layout = record_layout(&tys);
            let p = self.temp(ValType::I32);
            self.alloc_bytes(layout.size, layout.align);
            self.i(I::LocalSet(p));
            for ((t, off), a) in tys.iter().zip(&layout.offsets).zip(&call.args) {
                self.store_val(t, p, *off, |g| g.expr(a));
            }
            self.i(I::LocalGet(p));
        } else {
            for a in &call.args {
                self.expr(a);
                if !a.ty.is_scalar() {
                    let t = self.temp(ValType::I32);
                    self.i(I::LocalSet(t));
                    self.load_flat(&a.ty, t, 0);
                }
            }
        }
        let retptr = if canon.retptr {
            let r = self.temp(ValType::I32);
            self.alloc(sig.result.as_ref().expect("retptr implies a result"));
            self.i(I::LocalSet(r));
            self.i(I::LocalGet(r));
            Some(r)
        } else {
            None
        };
        let idx = self.ctx.import_funcs[call.import].expect("typeck rejects unsupported imports");
        self.i(I::Call(idx));
        if decl.is_async {
            // status = subtask << 4 | state; unless it already returned, wait for it
            let st = self.temp(ValType::I32);
            self.ins.extend([
                I::LocalSet(st),
                I::LocalGet(st),
                I::I32Const(0xf),
                I::I32And,
                I::I32Const(SUBTASK_RETURNED),
                I::I32Ne,
                I::If(BlockType::Empty),
                I::LocalGet(st),
                I::I32Const(4),
                I::I32ShrU,
                I::Call(self.ctx.wait_subtask()),
                I::End,
            ]);
            if let (Some(t), Some(r)) = (&sig.result, retptr) {
                self.i(I::LocalGet(r));
                if t.is_scalar() {
                    self.load_scalar(t, 0);
                }
            }
            return;
        }
        match (&sig.result, retptr) {
            (Some(_), Some(r)) => self.i(I::LocalGet(r)),
            (Some(t), None) if !t.is_scalar() => {
                // flat result: store it into fresh memory
                let slots: Vec<(u32, ValType)> =
                    t.flat().into_iter().map(|v| (self.temp(v), v)).collect();
                for (s, _) in slots.iter().rev() {
                    self.i(I::LocalSet(*s));
                }
                let p = self.temp(ValType::I32);
                self.alloc(t);
                self.i(I::LocalSet(p));
                self.store_flat(t, &slots, &mut 0, p, 0);
                self.i(I::LocalGet(p));
            }
            _ => {}
        }
    }

    // ---- expressions ----

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Const(c) => {
                self.ins.push(match *c {
                    Const::I32(v) => I::I32Const(v),
                    Const::I64(v) => I::I64Const(v),
                    Const::F32(v) => I::F32Const(v.into()),
                    Const::F64(v) => I::F64Const(v.into()),
                });
            }
            ExprKind::Param(i) => self.i(I::LocalGet(*i)),
            ExprKind::Local(id) => {
                let idx = self.local_of(*id);
                self.i(I::LocalGet(idx));
            }
            ExprKind::Binary(op, l, r) => {
                self.expr(l);
                self.expr(r);
                self.ins.push(binary(*op, &l.ty));
                self.normalize(&l.ty);
            }
            ExprKind::Compare(op, l, r) => {
                self.expr(l);
                self.expr(r);
                if l.ty == Ty::String {
                    self.i(I::Call(self.ctx.str_eq));
                    if *op == CmpOp::Ne {
                        self.i(I::I32Eqz);
                    }
                } else {
                    self.ins.push(compare(*op, &l.ty));
                }
            }
            ExprKind::And(l, r) => self.short_circuit(l, r, true),
            ExprKind::Or(l, r) => self.short_circuit(l, r, false),
            ExprKind::Call(call) => self.call(call),
            ExprKind::Not(x) => {
                self.expr(x);
                self.i(I::I32Eqz);
            }
            ExprKind::Str(s) => {
                let cell = self.data.string(s);
                self.i(I::I32Const(cell as i32));
            }
            ExprKind::TextJoin(a, b) => self.text_join(a, b),
            ExprKind::TextLength(a) => {
                self.expr(a);
                self.i(I::I32Load(mem(4, 2)));
            }
            ExprKind::ListLength(a) => {
                self.expr(a);
                self.i(I::I32Load(mem(4, 2)));
            }
            ExprKind::StreamWrite(stream, value) => self.write_item(stream, value.as_deref()),
            ExprKind::StreamRead(h) | ExprKind::FutureRead(h) => self.read_item(h, &e.ty),
            ExprKind::ListNew(items) => self.list_new(&e.ty, items),
            ExprKind::ListGet(l, i) => {
                let (Ty::List(elem) | Ty::FixedList(elem, _)) = &l.ty else {
                    unreachable!()
                };
                let (lt, it, at) = (
                    self.temp(ValType::I32),
                    self.temp(ValType::I32),
                    self.temp(ValType::I32),
                );
                self.expr(l);
                self.i(I::LocalSet(lt));
                self.expr(i);
                self.i(I::LocalSet(it));
                if let Ty::FixedList(_, n) = &l.ty {
                    // trap if idx >= N; the elements follow the address directly
                    self.ins.extend([
                        I::LocalGet(it),
                        I::I32Const(*n as i32),
                        I::I32GeU,
                        I::If(BlockType::Empty),
                        I::Unreachable,
                        I::End,
                        I::LocalGet(lt),
                        I::LocalGet(it),
                        I::I32Const(elem.size_align().0 as i32),
                        I::I32Mul,
                        I::I32Add,
                        I::LocalSet(at),
                    ]);
                } else {
                    // trap if idx >= len
                    self.ins.extend([
                        I::LocalGet(it),
                        I::LocalGet(lt),
                        I::I32Load(mem(4, 2)),
                        I::I32GeU,
                        I::If(BlockType::Empty),
                        I::Unreachable,
                        I::End,
                    ]);
                    self.elem_addr(lt, it, elem.size_align().0);
                    self.i(I::LocalSet(at));
                }
                self.load_val(elem, at, 0);
            }
            ExprKind::ListAppend(l, item) => self.list_append(l, item),
            ExprKind::Aggregate(items) => {
                let layout = e.ty.record_layout().expect("typeck checked the type");
                let p = self.temp(ValType::I32);
                self.alloc(&e.ty);
                self.i(I::LocalSet(p));
                for (it, off) in items.iter().zip(&layout.offsets) {
                    self.store_val(&it.ty, p, *off, |g| g.expr(it));
                }
                self.i(I::LocalGet(p));
            }
            ExprKind::Field(v, i) => {
                let layout = v.ty.record_layout().expect("typeck checked the type");
                let a = self.temp(ValType::I32);
                self.expr(v);
                self.i(I::LocalSet(a));
                self.load_val(&e.ty, a, layout.offsets[*i as usize]);
            }
            ExprKind::Variant { case, payload } => {
                let layout = e.ty.variant_layout().expect("typeck checked the type");
                let p = self.temp(ValType::I32);
                self.alloc(&e.ty);
                self.i(I::LocalSet(p));
                self.ins.push(I::LocalGet(p));
                self.ins.push(I::I32Const(*case as i32));
                self.ins.push(match layout.disc_size {
                    1 => I::I32Store8(mem(0, 0)),
                    2 => I::I32Store16(mem(0, 1)),
                    _ => I::I32Store(mem(0, 2)),
                });
                if let Some(v) = payload {
                    self.store_val(&v.ty, p, layout.payload_offset, |g| g.expr(v));
                }
                self.i(I::LocalGet(p));
            }
            ExprKind::Borrow(inner) => {
                self.expr(inner);
                let Ty::Resource(r) = &inner.ty else {
                    unreachable!("typeck only borrows own handles")
                };
                let f = &self.ctx.res[&r.key];
                if f.exported {
                    self.i(I::Call(f.rep));
                }
            }
            ExprKind::ResourceNew(state) => {
                let Ty::Resource(r) = &e.ty else {
                    unreachable!()
                };
                let new = self.ctx.res[&r.key].new;
                let (a, cell) = (self.temp(ValType::I32), self.temp(ValType::I32));
                self.expr(state);
                self.box_value(&state.ty);
                self.i(I::LocalSet(a));
                // the rep: a cell holding the address of the current state
                self.alloc_bytes(8, 4);
                self.i(I::LocalSet(cell));
                self.ins
                    .extend([I::LocalGet(cell), I::LocalGet(a), I::I32Store(mem(0, 2))]);
                self.ins.extend([I::LocalGet(cell), I::Call(new)]);
            }
            ExprKind::ResourceState(handle) => {
                self.expr(handle);
                self.i(I::I32Load(mem(0, 2)));
                if e.ty.is_scalar() {
                    self.load_scalar(&e.ty, 0);
                }
            }
            ExprKind::FlagsHas(v, mask) => {
                self.expr(v);
                self.ins.extend([
                    I::I32Const(*mask as i32),
                    I::I32And,
                    I::I32Const(0),
                    I::I32Ne,
                ]);
            }
        }
    }

    /// `[value] -> [address]`: the state-cell form of a value (scalars are boxed into
    /// fresh memory, memory values already are an address).
    fn box_value(&mut self, ty: &Ty) {
        if !ty.is_scalar() {
            return;
        }
        let (v, p) = (self.temp(val_type(ty)), self.temp(ValType::I32));
        self.i(I::LocalSet(v));
        self.alloc(ty);
        self.i(I::LocalSet(p));
        self.ins.extend([I::LocalGet(p), I::LocalGet(v)]);
        self.store_scalar(ty, 0);
        self.i(I::LocalGet(p));
    }

    /// Wraps the result of arithmetic on 8/16-bit integers back into range.
    fn normalize(&mut self, ty: &Ty) {
        match ty {
            Ty::U8 => self.ins.extend([I::I32Const(0xff), I::I32And]),
            Ty::U16 => self.ins.extend([I::I32Const(0xffff), I::I32And]),
            Ty::S8 => self.ins.push(I::I32Extend8S),
            Ty::S16 => self.ins.push(I::I32Extend16S),
            _ => {}
        }
    }

    fn text_join(&mut self, a: &Expr, b: &Expr) {
        let [ta, tb, n, p] = [(); 4].map(|()| self.temp(ValType::I32));
        self.expr(a);
        self.i(I::LocalSet(ta));
        self.expr(b);
        self.i(I::LocalSet(tb));
        self.ins.extend([
            I::LocalGet(ta),
            I::I32Load(mem(4, 2)),
            I::LocalGet(tb),
            I::I32Load(mem(4, 2)),
            I::I32Add,
            I::LocalSet(n),
            I::I32Const(0),
            I::I32Const(0),
            I::I32Const(1),
            I::LocalGet(n),
            I::Call(self.ctx.realloc),
            I::LocalSet(p),
            // copy a to p
            I::LocalGet(p),
            I::LocalGet(ta),
            I::I32Load(mem(0, 2)),
            I::LocalGet(ta),
            I::I32Load(mem(4, 2)),
            I::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            },
            // copy b to p + len(a)
            I::LocalGet(p),
            I::LocalGet(ta),
            I::I32Load(mem(4, 2)),
            I::I32Add,
            I::LocalGet(tb),
            I::I32Load(mem(0, 2)),
            I::LocalGet(tb),
            I::I32Load(mem(4, 2)),
            I::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            },
        ]);
        self.make_cell(p, n);
    }

    fn list_new(&mut self, ty: &Ty, items: &[Expr]) {
        if let Ty::FixedList(elem, _) = ty {
            // the elements are the value: no (ptr, len) cell
            let (size, _) = elem.size_align();
            let buf = self.temp(ValType::I32);
            self.alloc(ty);
            self.i(I::LocalSet(buf));
            for (i, it) in items.iter().enumerate() {
                self.store_val(elem, buf, size * i as u32, |g| g.expr(it));
            }
            self.i(I::LocalGet(buf));
            return;
        }
        let Ty::List(elem) = ty else { unreachable!() };
        let (size, align) = elem.size_align();
        let (buf, n) = (self.temp(ValType::I32), self.temp(ValType::I32));
        if items.is_empty() {
            // ptr 0, len 0
            self.i(I::I32Const(0));
            self.i(I::LocalSet(buf));
        } else {
            self.alloc_bytes(size * items.len() as u32, align);
            self.i(I::LocalSet(buf));
            for (i, it) in items.iter().enumerate() {
                self.store_val(elem, buf, size * i as u32, |g| g.expr(it));
            }
        }
        self.i(I::I32Const(items.len() as i32));
        self.i(I::LocalSet(n));
        self.make_cell(buf, n);
    }

    fn list_append(&mut self, l: &Expr, item: &Expr) {
        let Ty::List(elem) = &l.ty else {
            unreachable!()
        };
        let (size, align) = elem.size_align();
        let [lt, len, buf, new_len, end] = [(); 5].map(|()| self.temp(ValType::I32));
        let it = self.temp(val_type(elem));
        self.expr(l);
        self.i(I::LocalSet(lt));
        self.expr(item);
        self.i(I::LocalSet(it));
        self.ins.extend([
            I::LocalGet(lt),
            I::I32Load(mem(4, 2)),
            I::LocalSet(len),
            I::LocalGet(len),
            I::I32Const(1),
            I::I32Add,
            I::LocalSet(new_len),
            I::I32Const(0),
            I::I32Const(0),
            I::I32Const(align as i32),
            I::LocalGet(new_len),
            I::I32Const(size as i32),
            I::I32Mul,
            I::Call(self.ctx.realloc),
            I::LocalSet(buf),
            // copy the old items
            I::LocalGet(buf),
            I::LocalGet(lt),
            I::I32Load(mem(0, 2)),
            I::LocalGet(len),
            I::I32Const(size as i32),
            I::I32Mul,
            I::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            },
            // end = address of the new slot
            I::LocalGet(buf),
            I::LocalGet(len),
            I::I32Const(size as i32),
            I::I32Mul,
            I::I32Add,
            I::LocalSet(end),
        ]);
        self.store_val(elem, end, 0, |g| g.ins.push(I::LocalGet(it)));
        self.make_cell(buf, new_len);
    }

    /// `l && r` is `if l { r } else { 0 }`; `l || r` is `if l { 1 } else { r }`.
    fn short_circuit(&mut self, l: &Expr, r: &Expr, is_and: bool) {
        self.expr(l);
        self.i(I::If(BlockType::Result(ValType::I32)));
        if is_and {
            self.expr(r);
        } else {
            self.i(I::I32Const(1));
        }
        self.i(I::Else);
        if is_and {
            self.i(I::I32Const(0));
        } else {
            self.expr(r);
        }
        self.i(I::End);
    }
}

fn zero(v: ValType) -> I<'static> {
    match v {
        ValType::I64 => I::I64Const(0),
        ValType::F32 => I::F32Const(0.0f32.into()),
        ValType::F64 => I::F64Const(0.0f64.into()),
        _ => I::I32Const(0),
    }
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

/// Byte-wise string equality: `(a: i32, b: i32) -> i32` over `(ptr, len)` cells.
fn str_eq() -> WasmFunc {
    // params: 0 a, 1 b; locals: 2 len, 3 i
    let mut f = WasmFunc::new([(2, ValType::I32)]);
    let (m4, m0, b0) = (mem(4, 2), mem(0, 2), mem(0, 0));
    let ins = [
        I::LocalGet(0),
        I::I32Load(m4),
        I::LocalSet(2),
        I::LocalGet(2),
        I::LocalGet(1),
        I::I32Load(m4),
        I::I32Ne,
        I::If(BlockType::Empty),
        I::I32Const(0),
        I::Return,
        I::End,
        I::Block(BlockType::Empty),
        I::Loop(BlockType::Empty),
        I::LocalGet(3),
        I::LocalGet(2),
        I::I32GeU,
        I::BrIf(1),
        I::LocalGet(0),
        I::I32Load(m0),
        I::LocalGet(3),
        I::I32Add,
        I::I32Load8U(b0),
        I::LocalGet(1),
        I::I32Load(m0),
        I::LocalGet(3),
        I::I32Add,
        I::I32Load8U(b0),
        I::I32Ne,
        I::If(BlockType::Empty),
        I::I32Const(0),
        I::Return,
        I::End,
        I::LocalGet(3),
        I::I32Const(1),
        I::I32Add,
        I::LocalSet(3),
        I::Br(0),
        I::End,
        I::End,
        I::I32Const(1),
        I::End,
    ];
    for i in &ins {
        f.instruction(i);
    }
    f
}

fn binary(op: BinOp, ty: &Ty) -> I<'static> {
    match (ty, op) {
        (Ty::S32 | Ty::U32 | Ty::S8 | Ty::U8 | Ty::S16 | Ty::U16, BinOp::Add) => I::I32Add,
        (Ty::S32 | Ty::U32 | Ty::S8 | Ty::U8 | Ty::S16 | Ty::U16, BinOp::Sub) => I::I32Sub,
        (Ty::S32 | Ty::U32 | Ty::S8 | Ty::U8 | Ty::S16 | Ty::U16, BinOp::Mul) => I::I32Mul,
        (Ty::S32 | Ty::S8 | Ty::S16, BinOp::Div) => I::I32DivS,
        (Ty::U32 | Ty::U8 | Ty::U16, BinOp::Div) => I::I32DivU,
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
        _ => unreachable!("typeck rejects non-numeric arithmetic"),
    }
}

fn compare(op: CmpOp, ty: &Ty) -> I<'static> {
    use CmpOp::*;
    match ty {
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
        // everything else is an i32 (small ints are kept sign- / zero-extended)
        _ => match (op, ty.is_signed()) {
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
    }
}

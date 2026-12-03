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

use crate::ir::*;
use crate::types::{align_to, canon_sig, record_layout};
use std::collections::HashMap;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function as WasmFunc, FunctionSection, GlobalSection, GlobalType, ImportSection,
    Instruction as I, MemArg, MemArgTarget, MemorySection, MemoryType, Module, TypeSection,
    ValType,
};

const PAGE_SHIFT: i32 = 16;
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

fn internal_sig(sig: &Signature) -> (Vec<ValType>, Vec<ValType>) {
    (
        sig.params.iter().map(|(_, t)| val_type(t)).collect(),
        sig.result.iter().map(val_type).collect(),
    )
}

fn param_tys(sig: &Signature) -> Vec<Ty> {
    sig.params.iter().map(|(_, t)| t.clone()).collect()
}

/// Builds the core module for the given functions. `imports` is the world's import list
/// (as indexed by [`Call::import`]); the ones with an unsupported signature are skipped.
/// `resources` are the resources the module implements or uses.
pub fn module(funcs: &[Function], imports: &[FuncDecl], resources: &Resources) -> Vec<u8> {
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
        let canon = canon_sig(&param_tys(sig), sig.result.as_ref(), true);
        let ty = add_type(&mut types, canon.params, canon.results);
        let module = d.iface.as_deref().unwrap_or("$root");
        import_section.import(module, &d.name, EntityType::Function(ty));
        import_funcs[i] = Some(n_imports);
        n_imports += 1;
    }
    // Resource intrinsics.
    let mut res_fns: HashMap<String, ResFns> = HashMap::new();
    let mut intrinsic =
        |module: &str, name: String, params: Vec<ValType>, results: Vec<ValType>| {
            let ty = add_type(&mut types, params, results);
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

    // Function index space: imports, internal bodies, export wrappers, helpers.
    let needs_wrapper: Vec<bool> = funcs
        .iter()
        .map(|f| {
            let canon = canon_sig(&param_tys(&f.sig), f.sig.result.as_ref(), false);
            let (p, r) = internal_sig(&f.sig);
            canon.params != p || canon.results != r
        })
        .collect();
    let n_funcs = funcs.len() as u32;
    let n_wrappers = needs_wrapper.iter().filter(|w| **w).count() as u32;
    let realloc_idx = n_imports + n_funcs + n_wrappers;
    let ctx = Ctx {
        import_funcs: &import_funcs,
        imports,
        realloc: realloc_idx,
        str_eq: realloc_idx + 1,
        res: &res_fns,
    };
    let mut data = Data::default();

    for (i, f) in funcs.iter().enumerate() {
        let (p, r) = internal_sig(&f.sig);
        functions.function(add_type(&mut types, p, r));
        code.function(&FuncGen::body(&ctx, &mut data, f).finish());
        if !needs_wrapper[i] {
            exports.export(&f.key, ExportKind::Func, n_imports + i as u32);
        }
    }
    let mut next_wrapper = n_imports + n_funcs;
    for (i, f) in funcs.iter().enumerate() {
        if !needs_wrapper[i] {
            continue;
        }
        let canon = canon_sig(&param_tys(&f.sig), f.sig.result.as_ref(), false);
        functions.function(add_type(
            &mut types,
            canon.params.clone(),
            canon.results.clone(),
        ));
        code.function(&FuncGen::wrapper(&ctx, &mut data, f, &canon, n_imports + i as u32).finish());
        exports.export(&f.key, ExportKind::Func, next_wrapper);
        next_wrapper += 1;
    }

    // cabi_realloc(old_ptr, old_size, align, new_size) -> ptr
    functions.function(add_type(
        &mut types,
        vec![ValType::I32; 4],
        vec![ValType::I32],
    ));
    exports.export("cabi_realloc", ExportKind::Func, realloc_idx);
    code.function(&realloc());
    // str_eq(a, b) -> bool
    functions.function(add_type(
        &mut types,
        vec![ValType::I32; 2],
        vec![ValType::I32],
    ));
    code.function(&str_eq());
    // `[dtor]` of every exported resource: nothing to clean up (the memory is a bump heap).
    for (i, (r, _)) in resources.exported.iter().enumerate() {
        functions.function(add_type(&mut types, vec![ValType::I32], vec![]));
        let mut dtor = WasmFunc::new([]);
        dtor.instruction(&I::End);
        code.function(&dtor);
        exports.export(
            &format!("{}#[dtor]{}", r.iface, r.name),
            ExportKind::Func,
            realloc_idx + 2 + i as u32,
        );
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
        .section(&types)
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
    /// The resource intrinsics by resource key.
    res: &'a HashMap<String, ResFns>,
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
}

impl<'a> FuncGen<'a> {
    fn body(ctx: &'a Ctx<'a>, data: &'a mut Data, func: &'a Function) -> Self {
        let mut g = FuncGen {
            ctx,
            data,
            ins: Vec::new(),
            locals: func.locals.iter().map(val_type).collect(),
            n_params: func.sig.params.len() as u32,
            func: Some(func),
            has_result: func.sig.result.is_some(),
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
        g.stmts(&func.body);
        if !g.has_result {
            g.drop_borrows();
        }
        g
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
                // block { loop { br_if 1 (!cond); body; br 0 } }
                self.i(I::Block(BlockType::Empty));
                self.i(I::Loop(BlockType::Empty));
                self.expr(cond);
                self.i(I::I32Eqz);
                self.i(I::BrIf(1));
                self.stmts(body);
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
                self.stmts(body);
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
        let canon = canon_sig(&tys, sig.result.as_ref(), true);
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
            ExprKind::TextLength(a) | ExprKind::ListLength(a) => {
                self.expr(a);
                self.i(I::I32Load(mem(4, 2)));
            }
            ExprKind::ListNew(items) => self.list_new(&e.ty, items),
            ExprKind::ListGet(l, i) => {
                let Ty::List(elem) = &l.ty else {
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

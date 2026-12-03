//! The test notebook: markdown and code cells, and the compilation of a code cell into a
//! small *cell component*.
//!
//! A cell's world is generated (in the [`Resolve`] of the project, so it can refer to the
//! designed package's interfaces) and *imports* what the designed world *exports*:
//!
//! ```wit
//! package brickwit:notebook;
//! world cell {
//!   import cm:demo/stats;                       // every interface the designed world exports
//!   import calc: func(a: s32, b: s32) -> s32;   // every world-level function it exports
//!   import cell-sum: func() -> list<s32>;       // one per earlier cell the cell references
//!   import assert-failed: func(msg: string);    // failed assertions are reported here
//!   export run: func() -> T;                    // T = inferred type of the cell's VALUE
//! }
//! ```
//!
//! # Assertions
//!
//! `cm_assert` lowers to `if !cond { assert-failed(msg); unreachable }`: the host's
//! `assert-failed` import records the message, then the cell traps, so execution of the
//! cell ends at once and the host sees both the message and a trap from `run`.
//!
//! # Cell references
//!
//! `cm_cell_ref` (`extraState: {cell: name}`) calls the import `cell-<name>`, which the
//! host implements by returning the stored value of that earlier cell. Only *earlier* code
//! cells can be referenced, so there are no cycles. The result type of a reference is the
//! inferred result type of the referenced cell, found by analyzing that cell.
//!
//! Types from the designed world that are not defined in an interface the world exports
//! (world-level types, types of merely imported interfaces) are not supported in cells;
//! functions using them cannot be called and values of such types cannot be results.

use crate::blockly::{Block, Workspace};
use crate::blocks;
use crate::codegen;
use crate::component::{self, World};
use crate::error::{CompileError, Result};
use crate::ir::{FuncDecl, FuncKind, Function, Resources, Signature};
use crate::project::Project;
use crate::typeck::{self, CellEnv};
use crate::types::{Ty, TypeTable};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use wit_component::WitPrinter;
use wit_parser::{
    Docs, Function as WitFunction, FunctionKind, Handle, IndexMap, InterfaceId, Package, PackageId,
    PackageName, Param, Resolve, Span, Stability, Tuple, Type, TypeDef, TypeDefKind, TypeOwner,
    World as WitWorld, WorldId, WorldItem, WorldKey,
};

/// Name of the import a cell calls to report a failed assertion.
pub const ASSERT_IMPORT: &str = "assert-failed";
/// Prefix of the imports that supply the values of earlier cells.
pub const CELL_IMPORT_PREFIX: &str = "cell-";

/// The notebook stored in [`Project::notebook`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Notebook {
    #[serde(default)]
    pub cells: Vec<Cell>,
}

impl Notebook {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

/// A notebook cell. JSON: `{"kind": "markdown", "id", "text"}` or
/// `{"kind": "code", "id", "name", "workspace", "output"?}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Cell {
    Markdown {
        id: String,
        #[serde(default)]
        text: String,
    },
    Code {
        id: String,
        /// Name other cells refer to it by (kebab-case WIT label to be referenceable).
        #[serde(default)]
        name: String,
        /// Blockly workspace JSON with one `cm_cell` block.
        #[serde(default)]
        workspace: Value,
        /// Last output; owned by the app, opaque to core.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
    },
}

impl Cell {
    pub fn id(&self) -> &str {
        match self {
            Cell::Markdown { id, .. } | Cell::Code { id, .. } => id,
        }
    }
}

/// Result of [`analyze_cell`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CellAnalysis {
    /// Type key of the cell's result (the `VALUE` input); empty if the cell has none.
    pub result_type: String,
    /// Names of the earlier cells the cell references (in notebook order).
    pub refs: Vec<String>,
    /// The generated cell world, printed as WIT (for display).
    pub wit: String,
    /// Blockly toolbox for the cell's workspace.
    pub toolbox: Value,
    /// Interfaces the cell component imports (the designed world's exported interfaces).
    pub interfaces: Vec<String>,
    /// World-level functions the cell component imports: the designed world's exported
    /// functions, `cell-<name>` per referenced cell, and `assert-failed`.
    pub functions: Vec<String>,
}

/// The designed world, loaded once for all cells of a call.
struct Designed {
    resolve: Resolve,
    id: WorldId,
    /// The designed world's exports as functions a cell may call.
    imports: Vec<FuncDecl>,
    types: TypeTable,
    /// Interfaces the designed world exports: (name used in type keys, id).
    ifaces: Vec<(String, InterfaceId)>,
    /// What a cell sees of resources: those of the exported interfaces, all imported.
    resources: Resources,
}

impl Designed {
    fn load(project: &Project) -> Result<Designed> {
        let resolve = component::load_resolve(&project.sources)?;
        let worlds = component::worlds(&resolve);
        let (_, id) = component::select_world(&worlds, &project.world)
            .ok_or_else(|| CompileError::new("no world selected"))?;
        let ifaces: Vec<(String, InterfaceId)> = resolve.worlds[id]
            .exports
            .iter()
            .filter_map(|(key, item)| match item {
                WorldItem::Interface { id, .. } => Some((resolve.name_world_key(key), *id)),
                _ => None,
            })
            .collect();
        let world = World::new(&resolve, id)?;
        let imports = world
            .exports
            .iter()
            .map(|d| {
                let mut d = d.clone();
                if let Ok(sig) = &d.sig
                    && let Err(why) = allowed(
                        &ifaces,
                        sig.params.iter().map(|(_, t)| t).chain(&sig.result),
                    )
                {
                    d.sig = Err(why);
                }
                d
            })
            .collect();
        // The cell imports what the designed world exports: the built-ins of the streams and
        // futures of exported functions become imports (module without `[export]`).
        let mut types = world.types.clone();
        types.anchors.retain(|_, a| a.exported);
        for a in types.anchors.values_mut() {
            a.exported = false;
            if let Some(m) = a.module.strip_prefix("[export]") {
                a.module = m.to_owned();
            }
        }
        let resources = Resources {
            exported: Vec::new(),
            imported: world
                .resources
                .iter()
                .filter(|d| d.exported)
                .map(|d| d.ty.clone())
                .collect(),
        };
        drop(world);
        Ok(Designed {
            resolve,
            id,
            imports,
            types,
            ifaces,
            resources,
        })
    }
}

/// Checks that all named types belong to exported interfaces.
fn allowed<'a>(
    ifaces: &[(String, InterfaceId)],
    tys: impl Iterator<Item = &'a Ty>,
) -> std::result::Result<(), String> {
    let mut bad = None;
    for t in tys {
        t.walk(&mut |t| {
            let key = match t {
                Ty::Named(n) => &n.key,
                Ty::Resource(r) | Ty::Borrow(r) => &r.key,
                _ => return,
            };
            let ok = key
                .split_once('#')
                .is_some_and(|(iface, _)| ifaces.iter().any(|(i, _)| i == iface));
            if !ok && bad.is_none() {
                bad = Some(match key.split_once('#') {
                    Some((iface, name)) => format!(
                        "type `{name}` belongs to interface `{iface}`, which the designed world does not export (not supported in cells)"
                    ),
                    None => format!(
                        "type `{key}` is defined at world level (not supported in cells)"
                    ),
                });
            }
        });
    }
    bad.map_or(Ok(()), Err)
}

/// A cell checked and lowered, ready for codegen.
struct Prepared {
    function: Function,
    /// Everything the cell calls (indexed by `Call::import`).
    imports: Vec<FuncDecl>,
    refs: Vec<String>,
    result: Option<Ty>,
}

type Memo = HashMap<usize, Result<Option<Ty>>>;

fn is_kebab(s: &str) -> bool {
    !s.is_empty()
        && s.split('-').all(|w| {
            let mut c = w.chars();
            c.next().is_some_and(|f| f.is_ascii_lowercase())
                && c.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn parse_workspace(workspace: &Value, name: &str) -> Result<Workspace> {
    if workspace.is_null() {
        return Ok(Workspace::default());
    }
    serde_json::from_value(workspace.clone())
        .map_err(|e| CompileError::new(format!("invalid workspace JSON in cell '{name}': {e}")))
}

/// `(cell name, block id)` of every `cm_cell_ref` below `b` (and its successors).
fn collect_refs<'a>(b: &'a Block, out: &mut Vec<(&'a str, &'a str)>) -> Result<()> {
    for blk in b.chain() {
        if blk.ty == "cm_cell_ref" {
            let name = blk
                .extra_state
                .get("cell")
                .and_then(Value::as_str)
                .ok_or_else(|| CompileError::at(&blk.id, "cell reference names no cell"))?;
            out.push((name, &blk.id));
        }
        for input in blk.inputs.values() {
            for child in [&input.block, &input.shadow].into_iter().flatten() {
                collect_refs(child, out)?;
            }
        }
    }
    Ok(())
}

fn prepare(project: &Project, d: &Designed, pos: usize, memo: &mut Memo) -> Result<Prepared> {
    let Cell::Code {
        name, workspace, ..
    } = &project.notebook.cells[pos]
    else {
        return Err(CompileError::new("not a code cell"));
    };
    let ws = parse_workspace(workspace, name)?;
    let mut found = Vec::new();
    for b in &ws.blocks.blocks {
        collect_refs(b, &mut found)?;
    }

    // Resolve the references to earlier cells.
    let mut refs: Vec<(usize, String, Ty)> = Vec::new();
    for (rname, block_id) in found {
        let candidates: Vec<usize> = project
            .notebook
            .cells
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, Cell::Code { name, .. } if name == rname))
            .map(|(i, _)| i)
            .collect();
        let at = |msg: String| CompileError::at(block_id, msg);
        let q = match candidates[..] {
            [] => return Err(at(format!("unknown cell '{rname}'"))),
            [q] => q,
            _ => return Err(at(format!("several cells are named '{rname}'"))),
        };
        if q == pos {
            return Err(at(format!("cell '{rname}' cannot refer to itself")));
        }
        if q > pos {
            return Err(at(format!(
                "cell '{rname}' comes after this cell (forward reference); cells can only use earlier cells"
            )));
        }
        if !is_kebab(rname) {
            return Err(at(format!(
                "cell name '{rname}' cannot be referenced: use lowercase words separated by '-' (e.g. 'my-cell')"
            )));
        }
        if refs.iter().any(|(p, ..)| *p == q) {
            continue;
        }
        let ty = cell_result(project, d, q, memo)
            .map_err(|e| at(format!("cell '{rname}' has an error: {}", e.message)))?
            .ok_or_else(|| at(format!("cell '{rname}' has no result value")))?;
        refs.push((q, rname.to_owned(), ty));
    }
    refs.sort_by_key(|(q, ..)| *q);

    let mut imports = d.imports.clone();
    let mut env = CellEnv {
        refs: HashMap::new(),
        assert_failed: 0,
    };
    for (_, rname, ty) in &refs {
        env.refs.insert(rname.clone(), (imports.len(), ty.clone()));
        imports.push(FuncDecl {
            iface: None,
            name: format!("{CELL_IMPORT_PREFIX}{rname}"),
            kind: FuncKind::Freestanding,
            resource: None,
            is_async: false,
            sig: Ok(Signature {
                params: Vec::new(),
                result: Some(ty.clone()),
            }),
        });
    }
    env.assert_failed = imports.len();
    imports.push(FuncDecl {
        iface: None,
        name: ASSERT_IMPORT.to_owned(),
        kind: FuncKind::Freestanding,
        resource: None,
        is_async: false,
        sig: Ok(Signature {
            params: vec![("msg".to_owned(), Ty::String)],
            result: None,
        }),
    });
    // A designed export called like one of our imports would clash.
    for (i, a) in imports.iter().enumerate() {
        if a.iface.is_none()
            && imports[..i]
                .iter()
                .any(|b| b.iface.is_none() && b.name == a.name)
        {
            return Err(CompileError::new(format!(
                "the world exports a function named '{}', which clashes with a notebook import",
                a.name
            )));
        }
    }

    let function = typeck::check_cell(&ws, &imports, &d.types, &env)?;
    let result = function.sig.result.clone();
    if let Some(t) = &result
        && let Err(why) = allowed(&d.ifaces, std::iter::once(t))
    {
        let id = function.body.last().map_or("", |s| s.block_id.as_str());
        return Err(CompileError::at(id, format!("the cell's result: {why}")));
    }
    Ok(Prepared {
        function,
        imports,
        refs: refs.into_iter().map(|(_, n, _)| n).collect(),
        result,
    })
}

fn cell_result(project: &Project, d: &Designed, pos: usize, memo: &mut Memo) -> Result<Option<Ty>> {
    if let Some(r) = memo.get(&pos) {
        return r.clone();
    }
    let r = prepare(project, d, pos, memo).map(|p| p.result);
    memo.insert(pos, r.clone());
    r
}

fn find_code_cell(project: &Project, cell_id: &str) -> Result<usize> {
    let pos = project
        .notebook
        .cells
        .iter()
        .position(|c| c.id() == cell_id)
        .ok_or_else(|| CompileError::new(format!("no cell with id '{cell_id}'")))?;
    match project.notebook.cells[pos] {
        Cell::Code { .. } => Ok(pos),
        Cell::Markdown { .. } => Err(CompileError::new(format!(
            "cell '{cell_id}' is not a code cell"
        ))),
    }
}

// ---- generating the cell world ----

/// Builds the `wit_parser` form of the cell world inside the designed resolve.
struct WorldBuilder<'a> {
    resolve: &'a mut Resolve,
    ifaces: &'a [(String, InterfaceId)],
    world: WorldId,
    /// Type key -> world-level alias (a `use` of the interface's type).
    aliases: HashMap<String, Type>,
    /// World-level imports: the aliases first, then functions.
    items: IndexMap<WorldKey, WorldItem>,
}

impl WorldBuilder<'_> {
    fn alloc_type(&mut self, name: Option<String>, kind: TypeDefKind, owner: TypeOwner) -> Type {
        Type::Id(self.resolve.types.alloc(TypeDef {
            name,
            kind,
            owner,
            docs: Docs::default(),
            stability: Stability::Unknown,
            span: Span::default(),
            external_id: None,
        }))
    }

    /// The type for `ty`; named types become world-level aliases of interface types (the
    /// component model requires the world to import the types its functions mention).
    fn ty(&mut self, ty: &Ty) -> Result<Type> {
        let anon = |b: &mut Self, kind| b.alloc_type(None, kind, TypeOwner::None);
        Ok(match ty {
            Ty::Bool => Type::Bool,
            Ty::S8 => Type::S8,
            Ty::U8 => Type::U8,
            Ty::S16 => Type::S16,
            Ty::U16 => Type::U16,
            Ty::S32 => Type::S32,
            Ty::U32 => Type::U32,
            Ty::S64 => Type::S64,
            Ty::U64 => Type::U64,
            Ty::F32 => Type::F32,
            Ty::F64 => Type::F64,
            Ty::Char => Type::Char,
            Ty::String => Type::String,
            Ty::List(t) => {
                let t = self.ty(t)?;
                anon(self, TypeDefKind::List(t))
            }
            Ty::Option(t) => {
                let t = self.ty(t)?;
                anon(self, TypeDefKind::Option(t))
            }
            Ty::Result(ok, err) => {
                let ok = ok.as_deref().map(|t| self.ty(t)).transpose()?;
                let err = err.as_deref().map(|t| self.ty(t)).transpose()?;
                anon(self, TypeDefKind::Result(wit_parser::Result_ { ok, err }))
            }
            Ty::Tuple(ts) => {
                let types = ts.iter().map(|t| self.ty(t)).collect::<Result<Vec<_>>>()?;
                anon(self, TypeDefKind::Tuple(Tuple { types }))
            }
            Ty::FixedList(t, n) => {
                let t = self.ty(t)?;
                anon(self, TypeDefKind::FixedLengthList(t, *n))
            }
            Ty::Stream(t) => {
                let t = t.as_deref().map(|t| self.ty(t)).transpose()?;
                anon(self, TypeDefKind::Stream(t))
            }
            Ty::Future(t) => {
                let t = t.as_deref().map(|t| self.ty(t)).transpose()?;
                anon(self, TypeDefKind::Future(t))
            }
            Ty::StreamWriter(_) | Ty::FutureWriter(_) => {
                return Err(CompileError::new(
                    "stream and future writers cannot cross the component boundary",
                ));
            }
            Ty::Named(n) => self.alias(&n.key, &n.name)?,
            Ty::Resource(r) => {
                let alias = self.alias(&r.key, &r.name)?;
                let Type::Id(alias) = alias else {
                    unreachable!()
                };
                anon(self, TypeDefKind::Handle(Handle::Own(alias)))
            }
            Ty::Borrow(r) => {
                let alias = self.alias(&r.key, &r.name)?;
                let Type::Id(alias) = alias else {
                    unreachable!()
                };
                anon(self, TypeDefKind::Handle(Handle::Borrow(alias)))
            }
        })
    }

    /// The world-level alias of the named type `key` of an exported interface.
    fn alias(&mut self, key: &str, name: &str) -> Result<Type> {
        if let Some(t) = self.aliases.get(key) {
            return Ok(*t);
        }
        let real = key
                    .split_once('#')
                    .and_then(|(iface, name)| {
                        let (_, i) = self.ifaces.iter().find(|(i, _)| i == iface)?;
                        self.resolve.interfaces[*i].types.get(name).copied()
                    })
                    .ok_or_else(|| {
                        CompileError::new(format!(
                            "type `{key}` is not defined in an interface the designed world exports (not supported in cells)"
                        ))
                    })?;
        let mut name = name.to_owned();
        while self.items.contains_key(&WorldKey::Name(name.clone())) {
            name.push_str("-2");
        }
        let alias = self.alloc_type(
            Some(name.clone()),
            TypeDefKind::Type(Type::Id(real)),
            TypeOwner::World(self.world),
        );
        let Type::Id(id) = alias else { unreachable!() };
        self.items.insert(
            WorldKey::Name(name),
            WorldItem::Type {
                id,
                span: Span::default(),
            },
        );
        self.aliases.insert(key.to_owned(), alias);
        Ok(alias)
    }

    fn function(&mut self, name: &str, sig: &Signature, is_async: bool) -> Result<WitFunction> {
        let mut params = Vec::new();
        for (n, t) in &sig.params {
            params.push(Param {
                name: n.clone(),
                ty: self.ty(t)?,
                span: Span::default(),
            });
        }
        let result = sig.result.as_ref().map(|t| self.ty(t)).transpose()?;
        Ok(WitFunction {
            name: name.to_owned(),
            kind: if is_async {
                FunctionKind::AsyncFreestanding
            } else {
                FunctionKind::Freestanding
            },
            params,
            result,
            docs: Docs::default(),
            stability: Stability::Unknown,
            span: Span::default(),
            external_id: None,
        })
    }
}

/// Interfaces (other than `i`) whose types `i` uses, so they must be imported too.
fn interface_deps(resolve: &Resolve, i: InterfaceId) -> Vec<InterfaceId> {
    let mut out = Vec::new();
    for t in resolve.interfaces[i].types.values() {
        if let TypeDefKind::Type(Type::Id(target)) = &resolve.types[*t].kind
            && let TypeOwner::Interface(j) = resolve.types[*target].owner
            && j != i
            && !out.contains(&j)
        {
            out.push(j);
        }
    }
    out
}

/// Adds the cell world for `p` to the designed resolve; returns its id and package.
fn build_world(d: &mut Designed, p: &Prepared) -> Result<(WorldId, PackageId)> {
    let name = PackageName {
        namespace: "brickwit".into(),
        name: "notebook".into(),
        version: None,
    };
    let pkg = d.resolve.packages.alloc(Package {
        name: name.clone(),
        docs: Docs::default(),
        interfaces: Default::default(),
        worlds: Default::default(),
    });
    d.resolve.package_names.insert(name, pkg);
    let world = d.resolve.worlds.alloc(WitWorld {
        name: "cell".into(),
        imports: IndexMap::default(),
        exports: IndexMap::default(),
        package: Some(pkg),
        docs: Docs::default(),
        stability: Stability::Unknown,
        includes: Vec::new(),
        span: Span::default(),
    });
    d.resolve.packages[pkg].worlds.insert("cell".into(), world);

    // Imported interfaces: the designed world's exported ones (plus what they use).
    let mut imports: IndexMap<WorldKey, WorldItem> = IndexMap::default();
    let exported: Vec<(WorldKey, WorldItem)> = d.resolve.worlds[d.id]
        .exports
        .iter()
        .filter(|(_, item)| matches!(item, WorldItem::Interface { .. }))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (key, item) in &exported {
        if let WorldItem::Interface { id, .. } = item {
            for dep in interface_deps(&d.resolve, *id) {
                imports
                    .entry(WorldKey::Interface(dep))
                    .or_insert(WorldItem::Interface {
                        id: dep,
                        stability: Stability::Unknown,
                        span: Span::default(),
                        docs: Docs::default(),
                        external_id: None,
                    });
            }
        }
        imports.insert(key.clone(), item.clone());
    }

    let mut b = WorldBuilder {
        resolve: &mut d.resolve,
        ifaces: &d.ifaces,
        world,
        aliases: HashMap::new(),
        items: IndexMap::default(),
    };
    // World-level functions: the exports of the designed world, `cell-*`, `assert-failed`.
    let mut funcs = Vec::new();
    for decl in p.imports.iter().filter(|d| d.iface.is_none()) {
        if let Ok(sig) = &decl.sig {
            funcs.push((
                decl.name.clone(),
                b.function(&decl.name, sig, decl.is_async)?,
            ));
        }
    }
    let run = b.function("run", &p.function.sig, p.function.is_async)?;
    // Type aliases go before the functions using them.
    imports.extend(std::mem::take(&mut b.items));
    for (name, f) in funcs {
        imports.insert(WorldKey::Name(name), WorldItem::Function(f));
    }
    let w = &mut d.resolve.worlds[world];
    w.imports = imports;
    w.exports
        .insert(WorldKey::Name("run".into()), WorldItem::Function(run));
    Ok((world, pkg))
}

/// Analyzes a code cell: infers its result type, finds the cells it references, prints
/// the generated cell world and builds the cell's toolbox. Fails with a [`CompileError`]
/// (block id included where there is one) if the cell does not type check.
pub fn analyze_cell(project: &Project, cell_id: &str) -> Result<CellAnalysis> {
    let pos = find_code_cell(project, cell_id)?;
    let mut d = Designed::load(project)?;
    let p = prepare(project, &d, pos, &mut Memo::new())?;
    let (_, pkg) = build_world(&mut d, &p)?;
    let mut printer = WitPrinter::default();
    printer
        .print(&d.resolve, pkg, &[])
        .map_err(|e| CompileError::new(format!("cannot print WIT: {e:#}")))?;

    let cells: Vec<String> = project.notebook.cells[..pos]
        .iter()
        .filter_map(|c| match c {
            Cell::Code { name, .. } if !name.is_empty() => Some(name.clone()),
            _ => None,
        })
        .collect();
    let toolbox = blocks::cell_toolbox(&World::new(&d.resolve, d.id)?, &cells);
    Ok(CellAnalysis {
        result_type: p.result.as_ref().map(Ty::key).unwrap_or_default(),
        refs: p.refs,
        wit: String::from(printer.output),
        toolbox,
        interfaces: d.ifaces.iter().map(|(n, _)| n.clone()).collect(),
        functions: p
            .imports
            .iter()
            .filter(|f| f.iface.is_none() && f.sig.is_ok())
            .map(|f| f.name.clone())
            .collect(),
    })
}

/// Compiles a code cell into a component implementing the generated cell world (see the
/// module docs): it exports `run`, whose result is the cell's `VALUE`.
pub fn compile_cell(project: &Project, cell_id: &str) -> Result<Vec<u8>> {
    let pos = find_code_cell(project, cell_id)?;
    let mut d = Designed::load(project)?;
    let p = prepare(project, &d, pos, &mut Memo::new())?;
    let (id, _) = build_world(&mut d, &p)?;
    let world = World::new(&d.resolve, id)?;
    let core = codegen::module(
        std::slice::from_ref(&p.function),
        &p.imports,
        &d.resources,
        &world.types,
    );
    world.encode(core)
}

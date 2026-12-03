//! WIT handling and componentization of the core module.

use crate::analysis::FuncInfo;
use crate::error::{CompileError, Result};
use crate::ir::{FuncDecl, FuncKind, Resources, Signature};
use crate::project::{Source, SourceKind, decode_base64};
use crate::types::{Anchor, Named, Resource, Ty, TypeDef, TypeTable};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use wit_component::{
    ComponentEncoder, DecodedWasm, StringEncoding, WitPrinter, decode, embed_component_metadata,
};
use wit_parser::{
    FunctionKind, FutureIntrinsic, Handle, InterfaceId, LiftLowerAbi, ManglingAndAbi, Resolve,
    StreamIntrinsic, Type, TypeDefKind, TypeId, TypeOwner, UnresolvedPackageGroup, WasmImport,
    WorldId, WorldItem, WorldKey,
};

fn wit_err(source: &str, e: impl std::fmt::Display) -> CompileError {
    CompileError::new(format!("{source}: {e:#}"))
}

/// Builds one [`Resolve`] from all sources. `.wasm` sources are decoded and merged
/// first; `.wit` sources may depend on each other (and on the wasm packages) in any order.
pub fn load_resolve(sources: &[Source]) -> Result<Resolve> {
    let mut resolve = Resolve::default();
    let mut groups = Vec::new();
    let mut wasm_sources = 0;
    for s in sources {
        match &s.kind {
            SourceKind::Wasm { base64 } => {
                let bytes = decode_base64(base64).map_err(|e| wit_err(&s.name, e))?;
                let decoded = decode(&bytes).map_err(|e| wit_err(&s.name, e))?;
                let (DecodedWasm::Component(mut r, _) | DecodedWasm::WitPackage(mut r, _)) =
                    decoded;
                if wasm_sources > 0 {
                    rename_synthetic_package(&mut r, wasm_sources);
                }
                wasm_sources += 1;
                resolve.merge(r).map_err(|e| wit_err(&s.name, e))?;
            }
            SourceKind::Wit { text } => {
                let group = UnresolvedPackageGroup::parse(&s.name, text)
                    .map_err(|(_, e)| wit_err(&s.name, e))?;
                groups.push(group);
            }
        }
    }
    if !groups.is_empty() {
        let main = groups.remove(0);
        resolve
            .push_groups(main, groups)
            .map_err(|e| CompileError::new(format!("WIT error: {e:#}")))?;
    }
    Ok(resolve)
}

/// Decoding a component synthesizes the package `root:component` holding its world. Gives
/// it a unique name so several components can be merged into one `Resolve`.
fn rename_synthetic_package(resolve: &mut Resolve, n: usize) {
    let old: Vec<_> = resolve
        .package_names
        .keys()
        .filter(|k| k.namespace == "root" && k.name == "component")
        .cloned()
        .collect();
    for key in old {
        let id = resolve.package_names.shift_remove(&key).unwrap();
        let mut new = key;
        new.name = format!("component-{n}");
        resolve.packages[id].name = new.clone();
        resolve.package_names.insert(new, id);
    }
}

/// Names of the interfaces exported by a component given as base64 (empty if it is no
/// component or cannot be decoded).
pub fn wasm_exports(base64: &str) -> Vec<String> {
    let Ok(bytes) = decode_base64(base64) else {
        return Vec::new();
    };
    wasm_exports_bytes(&bytes)
}

pub fn wasm_exports_bytes(bytes: &[u8]) -> Vec<String> {
    if !wasmparser::Parser::is_component(bytes) {
        return Vec::new();
    }
    let Ok(DecodedWasm::Component(resolve, world)) = decode(bytes) else {
        return Vec::new();
    };
    resolve.worlds[world]
        .exports
        .iter()
        .filter(|(_, item)| matches!(item, WorldItem::Interface { .. }))
        .map(|(key, _)| resolve.name_world_key(key))
        .collect()
}

/// All named worlds as `(qualified id, id)`. The worlds that decoding a component source
/// synthesizes (package `root:component*`) are left out unless there is nothing else.
pub fn worlds(resolve: &Resolve) -> Vec<(String, WorldId)> {
    let all: Vec<(String, WorldId, bool)> = resolve
        .worlds
        .iter()
        .filter_map(|(id, w)| {
            let pkg = &resolve.packages[w.package?];
            let mut name = format!("{}:{}/{}", pkg.name.namespace, pkg.name.name, w.name);
            if let Some(v) = &pkg.name.version {
                name.push_str(&format!("@{v}"));
            }
            let synthetic = pkg.name.namespace == "root" && pkg.name.name.starts_with("component");
            Some((name, id, synthetic))
        })
        .collect();
    let keep_synthetic = all.iter().all(|(_, _, synthetic)| *synthetic);
    all.into_iter()
        .filter(|(_, _, synthetic)| keep_synthetic || !synthetic)
        .map(|(n, id, _)| (n, id))
        .collect()
}

/// Picks the world named by `want`: a qualified id, or a bare world name if unique.
/// An empty `want` selects the only world, if there is exactly one.
pub fn select_world(worlds: &[(String, WorldId)], want: &str) -> Option<(String, WorldId)> {
    let found = |f: &dyn Fn(&str) -> bool| {
        let mut it = worlds.iter().filter(|(n, _)| f(n));
        let first = it.next()?;
        it.next().is_none().then(|| first.clone())
    };
    if want.is_empty() {
        return found(&|_| true);
    }
    worlds
        .iter()
        .find(|(n, _)| n == want)
        .cloned()
        .or_else(|| found(&|n| !want.contains('/') && n.rsplit('/').next() == Some(want)))
}

/// A selected world: the functions we implement and the functions we may call.
pub struct World<'a> {
    resolve: &'a Resolve,
    id: WorldId,
    pub exports: Vec<FuncDecl>,
    pub imports: Vec<FuncDecl>,
    /// Display info, parallel to `exports` / `imports`.
    pub export_info: Vec<FuncInfo>,
    pub import_info: Vec<FuncInfo>,
    /// Named types reachable from the world.
    pub types: TypeTable,
    /// Every resource of the world's interfaces.
    pub resources: Vec<ResourceDecl>,
}

/// A resource and its functions (as keys of `exports` / `imports`, `iface#func`).
#[derive(Debug, Clone)]
pub struct ResourceDecl {
    pub ty: Rc<Resource>,
    /// The world exports the interface that defines the resource (we implement it).
    pub exported: bool,
    pub constructor: Option<String>,
    pub methods: Vec<String>,
    pub statics: Vec<String>,
}

impl<'a> World<'a> {
    pub fn new(resolve: &'a Resolve, id: WorldId) -> Result<World<'a>> {
        let mut w = World {
            resolve,
            id,
            exports: Vec::new(),
            imports: Vec::new(),
            export_info: Vec::new(),
            import_info: Vec::new(),
            types: TypeTable::default(),
            resources: Vec::new(),
        };
        let world = &resolve.worlds[id];
        let mut conv = Converter {
            resolve,
            table: TypeTable::default(),
            iface_names: HashMap::new(),
            owners: HashMap::new(),
        };
        let mut exported_ifaces = HashSet::new();
        for (is_export, items) in [(true, &world.exports), (false, &world.imports)] {
            for (key, item) in items {
                if let WorldItem::Interface { id, .. } = item {
                    conv.iface_names
                        .entry(*id)
                        .or_insert_with(|| resolve.name_world_key(key));
                    if is_export {
                        exported_ifaces.insert(*id);
                    }
                }
            }
        }
        let mut res_funcs: Vec<(String, FuncKind, String)> = Vec::new();
        for (is_export, items) in [(true, &world.exports), (false, &world.imports)] {
            for (key, item) in items {
                let iface_name = resolve.name_world_key(key);
                match item {
                    WorldItem::Function(f) => {
                        w.add(&mut conv, is_export, None, f, &mut res_funcs)?;
                    }
                    WorldItem::Interface { id, .. } => {
                        for f in resolve.interfaces[*id].functions.values() {
                            w.add(
                                &mut conv,
                                is_export,
                                Some((key, &iface_name)),
                                f,
                                &mut res_funcs,
                            )?;
                        }
                        // Also the types the interface defines (unsupported ones are skipped).
                        for t in resolve.interfaces[*id].types.values() {
                            let _ = conv.convert(&Type::Id(*t));
                        }
                    }
                    WorldItem::Type { id, .. } => {
                        let _ = conv.convert(&Type::Id(*id));
                    }
                }
            }
        }
        w.resources = conv
            .table
            .resources
            .values()
            .map(|r| {
                let mut d = ResourceDecl {
                    ty: r.clone(),
                    exported: conv
                        .owners
                        .get(&r.key)
                        .is_some_and(|i| exported_ifaces.contains(i)),
                    constructor: None,
                    methods: Vec::new(),
                    statics: Vec::new(),
                };
                for (_, kind, func) in res_funcs.iter().filter(|(k, ..)| *k == r.key) {
                    match kind {
                        FuncKind::Constructor => d.constructor = Some(func.clone()),
                        FuncKind::Method => d.methods.push(func.clone()),
                        FuncKind::Static => d.statics.push(func.clone()),
                        FuncKind::Freestanding => {}
                    }
                }
                d
            })
            .collect();
        w.types = conv.table;
        Ok(w)
    }

    /// The resources a module compiled for this world implements (exported ones, with the
    /// state type chosen in `states`: resource key -> type key) and uses.
    pub fn module_resources(&self, states: &BTreeMap<String, String>) -> Result<Resources> {
        let mut out = Resources::default();
        for d in &self.resources {
            if !d.exported {
                out.imported.push(d.ty.clone());
                continue;
            }
            let key = &d.ty.key;
            let text = states.get(key).filter(|t| !t.trim().is_empty()).ok_or_else(|| {
                CompileError::new(format!(
                    "exported resource '{key}' has no state type: choose one in the project's resource_state"
                ))
            })?;
            let ty = self.types.parse(text).map_err(|e| {
                CompileError::new(format!(
                    "state type '{text}' of resource '{key}' is invalid: {e}"
                ))
            })?;
            if matches!(ty, Ty::Borrow(_)) {
                return Err(CompileError::new(format!(
                    "state type of resource '{key}' cannot be a borrow"
                )));
            }
            out.exported.push((d.ty.clone(), ty));
        }
        Ok(out)
    }

    fn add(
        &mut self,
        conv: &mut Converter,
        is_export: bool,
        iface: Option<(&WorldKey, &str)>,
        f: &wit_parser::Function,
        res_funcs: &mut Vec<(String, FuncKind, String)>,
    ) -> Result<()> {
        let (decl, info) = describe(conv, iface.map(|(_, n)| n), f)?;
        if decl.sig.is_ok() {
            conv.anchors(iface.map(|(k, _)| k), is_export, f);
        }
        if let Some(r) = &decl.resource {
            res_funcs.push((r.key.clone(), decl.kind, decl.key()));
        }
        if is_export {
            self.exports.push(decl);
            self.export_info.push(info);
        } else {
            self.imports.push(decl);
            self.import_info.push(info);
        }
        Ok(())
    }

    /// Every distinct parameter and result type of the world's supported functions.
    pub fn signature_types(&self) -> Vec<Ty> {
        let mut out: Vec<Ty> = Vec::new();
        for d in self.exports.iter().chain(&self.imports) {
            if let Ok(sig) = &d.sig {
                for t in sig.params.iter().map(|(_, t)| t).chain(&sig.result) {
                    if !out.contains(t) {
                        out.push(t.clone());
                    }
                }
            }
        }
        out
    }

    /// Embeds the world's metadata into `core` and turns it into a component.
    pub fn encode(&self, mut core: Vec<u8>) -> Result<Vec<u8>> {
        let err = |e: anyhow::Error| CompileError::new(format!("component encoding failed: {e:#}"));
        embed_component_metadata(
            &mut core,
            self.resolve,
            self.id,
            StringEncoding::UTF8,
            false,
        )
        .map_err(err)?;
        ComponentEncoder::default()
            .module(&core)
            .map_err(err)?
            .validate(true)
            .encode()
            .map_err(err)
    }
}

fn type_text(resolve: &Resolve, ty: &Type) -> Result<String> {
    let mut p = WitPrinter::default();
    p.print_type_name(resolve, ty)
        .map_err(|e| CompileError::new(format!("cannot print type: {e:#}")))?;
    Ok(String::from(p.output))
}

/// Converts `wit_parser` types to [`Ty`], collecting the named types on the way.
struct Converter<'a> {
    resolve: &'a Resolve,
    table: TypeTable,
    /// Name of each interface of the world as the core module names it.
    iface_names: HashMap<InterfaceId, String>,
    /// Defining interface of each resource key.
    owners: HashMap<String, InterfaceId>,
}

impl Converter<'_> {
    /// Records the canonical built-ins of the stream and future types in `f`'s signature
    /// (the first function that mentions a type provides them).
    fn anchors(&mut self, key: Option<&WorldKey>, exported: bool, f: &wit_parser::Function) {
        let resolve = self.resolve;
        for id in f.find_futures_and_streams(resolve) {
            let Ok(ty) = self.convert(&Type::Id(id)) else {
                continue;
            };
            if self.table.anchors.contains_key(&ty.key()) {
                continue;
            }
            let mangling = ManglingAndAbi::Legacy(LiftLowerAbi::Sync);
            let name = |intrinsic: u8, async_: bool| {
                let import = match &resolve.types[id].kind {
                    TypeDefKind::Stream(_) => WasmImport::StreamIntrinsic {
                        interface: key,
                        func: f,
                        ty: Some(id),
                        intrinsic: match intrinsic {
                            0 => StreamIntrinsic::New,
                            1 => StreamIntrinsic::Read,
                            2 => StreamIntrinsic::Write,
                            3 => StreamIntrinsic::DropReadable,
                            4 => StreamIntrinsic::DropWritable,
                            _ => StreamIntrinsic::CancelRead,
                        },
                        exported,
                        async_,
                    },
                    _ => WasmImport::FutureIntrinsic {
                        interface: key,
                        func: f,
                        ty: Some(id),
                        intrinsic: match intrinsic {
                            0 => FutureIntrinsic::New,
                            1 => FutureIntrinsic::Read,
                            2 => FutureIntrinsic::Write,
                            3 => FutureIntrinsic::DropReadable,
                            4 => FutureIntrinsic::DropWritable,
                            _ => FutureIntrinsic::CancelRead,
                        },
                        exported,
                        async_,
                    },
                };
                resolve.wasm_import_name(mangling, import)
            };
            let (module, new) = name(0, false);
            self.table.anchors.insert(
                ty.key(),
                Anchor {
                    module,
                    exported,
                    new,
                    read: name(1, true).1,
                    write: name(2, true).1,
                    drop_readable: name(3, false).1,
                    drop_writable: name(4, false).1,
                    cancel_read: name(5, false).1,
                },
            );
        }
    }
}

impl Converter<'_> {
    fn convert(&mut self, t: &Type) -> std::result::Result<Ty, String> {
        Ok(match t {
            Type::Bool => Ty::Bool,
            Type::S8 => Ty::S8,
            Type::U8 => Ty::U8,
            Type::S16 => Ty::S16,
            Type::U16 => Ty::U16,
            Type::S32 => Ty::S32,
            Type::U32 => Ty::U32,
            Type::S64 => Ty::S64,
            Type::U64 => Ty::U64,
            Type::F32 => Ty::F32,
            Type::F64 => Ty::F64,
            Type::Char => Ty::Char,
            Type::String => Ty::String,
            Type::ErrorContext => return Err("`error-context` is not supported".into()),
            Type::Id(id) => self.convert_id(*id)?,
        })
    }

    fn opt(&mut self, t: &Option<Type>) -> std::result::Result<Option<Rc<Ty>>, String> {
        t.as_ref().map(|t| self.convert(t).map(Rc::new)).transpose()
    }

    fn named(&mut self, id: TypeId, def: TypeDef) -> Ty {
        let resolve = self.resolve;
        let td = &resolve.types[id];
        let name = td.name.clone().unwrap_or_default();
        let key = match &td.owner {
            TypeOwner::Interface(i) => {
                let iface = &resolve.interfaces[*i];
                let prefix = resolve
                    .id_of(*i)
                    .or_else(|| iface.name.clone())
                    .unwrap_or_else(|| "anonymous".to_owned());
                format!("{prefix}#{name}")
            }
            _ => name.clone(),
        };
        let named = self
            .table
            .named
            .entry(key.clone())
            .or_insert_with(|| {
                Rc::new(Named {
                    key,
                    name,
                    docs: td.docs.contents.clone().unwrap_or_default(),
                    def,
                })
            })
            .clone();
        Ty::Named(named)
    }

    /// Like [`Self::convert`] for a parameter type, where `borrow<R>` is allowed.
    fn convert_param(&mut self, t: &Type) -> std::result::Result<Ty, String> {
        if let Type::Id(id) = t
            && let TypeDefKind::Handle(Handle::Borrow(r)) = &self.resolve.types[*id].kind
        {
            return Ok(Ty::Borrow(self.resource(*r)?));
        }
        self.convert(t)
    }

    /// The resource that `id` (a resource or an alias of one) stands for.
    fn resource(&mut self, mut id: TypeId) -> std::result::Result<Rc<Resource>, String> {
        let resolve = self.resolve;
        loop {
            match &resolve.types[id].kind {
                TypeDefKind::Resource => break,
                TypeDefKind::Type(Type::Id(next)) => id = *next,
                _ => return Err("a handle must refer to a resource".into()),
            }
        }
        let td = &resolve.types[id];
        let TypeOwner::Interface(iface) = td.owner else {
            return Err("resources defined outside an interface are not supported yet".into());
        };
        let name = td.name.clone().unwrap_or_default();
        let iface_name = self
            .iface_names
            .get(&iface)
            .cloned()
            .or_else(|| resolve.id_of(iface))
            .unwrap_or_else(|| "anonymous".to_owned());
        let key = format!("{iface_name}#{name}");
        self.owners.insert(key.clone(), iface);
        Ok(self
            .table
            .resources
            .entry(key.clone())
            .or_insert_with(|| {
                Rc::new(Resource {
                    key,
                    name,
                    docs: td.docs.contents.clone().unwrap_or_default(),
                    iface: iface_name,
                })
            })
            .clone())
    }

    fn convert_id(&mut self, id: TypeId) -> std::result::Result<Ty, String> {
        let resolve = self.resolve;
        let td = &resolve.types[id];
        Ok(match &td.kind {
            TypeDefKind::Record(r) => {
                let fields = r
                    .fields
                    .iter()
                    .map(|f| Ok((f.name.clone(), self.convert(&f.ty)?)))
                    .collect::<std::result::Result<Vec<_>, String>>()?;
                self.named(id, TypeDef::Record(fields))
            }
            TypeDefKind::Variant(v) => {
                let cases = v
                    .cases
                    .iter()
                    .map(|c| {
                        let t = c.ty.as_ref().map(|t| self.convert(t)).transpose()?;
                        Ok((c.name.clone(), t))
                    })
                    .collect::<std::result::Result<Vec<_>, String>>()?;
                self.named(id, TypeDef::Variant(cases))
            }
            TypeDefKind::Enum(e) => {
                let cases = e.cases.iter().map(|c| c.name.clone()).collect();
                self.named(id, TypeDef::Enum(cases))
            }
            TypeDefKind::Flags(f) => {
                if f.flags.len() > 32 {
                    return Err("flags with more than 32 members are not supported".into());
                }
                let flags = f.flags.iter().map(|c| c.name.clone()).collect();
                self.named(id, TypeDef::Flags(flags))
            }
            TypeDefKind::Tuple(t) => Ty::Tuple(
                t.types
                    .iter()
                    .map(|t| self.convert(t))
                    .collect::<std::result::Result<_, _>>()?,
            ),
            TypeDefKind::Option(t) => Ty::Option(Rc::new(self.convert(t)?)),
            TypeDefKind::Result(r) => Ty::Result(self.opt(&r.ok)?, self.opt(&r.err)?),
            TypeDefKind::List(t) => Ty::List(Rc::new(self.convert(t)?)),
            TypeDefKind::Type(t) => self.convert(t)?,
            TypeDefKind::Resource => Ty::Resource(self.resource(id)?),
            TypeDefKind::Handle(Handle::Own(r)) => Ty::Resource(self.resource(*r)?),
            TypeDefKind::Handle(Handle::Borrow(_)) => {
                return Err("borrow handles are only supported as direct parameters".into());
            }
            TypeDefKind::Future(t) => Ty::Future(self.opt(t)?),
            TypeDefKind::Stream(t) => Ty::Stream(self.opt(t)?),
            TypeDefKind::Map(..) => return Err("`map` is not supported yet".into()),
            TypeDefKind::FixedLengthList(t, n) => Ty::FixedList(Rc::new(self.convert(t)?), *n),
            TypeDefKind::Unknown => return Err("unknown type".into()),
        })
    }
}

fn describe(
    conv: &mut Converter,
    iface: Option<&str>,
    f: &wit_parser::Function,
) -> Result<(FuncDecl, FuncInfo)> {
    let resolve = conv.resolve;
    let result = f.result.as_ref();

    // Converts a type or explains why it is unsupported.
    let mut convert = |t: &Type, param: bool| -> std::result::Result<Ty, String> {
        let converted = if param {
            conv.convert_param(t)
        } else {
            conv.convert(t)
        };
        converted.map_err(|why| {
            format!(
                "type `{}` not supported yet: {why}",
                type_text(resolve, t).unwrap_or_default()
            )
        })
    };
    let mut params_info = Vec::new();
    let mut converted = Vec::new();
    let mut failure = None;
    for p in &f.params {
        let text = match convert(&p.ty, true) {
            Ok(ty) => {
                converted.push((p.name.clone(), ty.clone()));
                ty.key()
            }
            Err(e) => {
                failure.get_or_insert(e);
                type_text(resolve, &p.ty)?
            }
        };
        params_info.push(crate::analysis::ParamInfo {
            name: p.name.clone(),
            ty: text,
        });
    }
    let mut result_ty = None;
    let result_info = match result {
        None => None,
        Some(t) => Some(match convert(t, false) {
            Ok(ty) => {
                result_ty = Some(ty.clone());
                ty.key()
            }
            Err(e) => {
                failure.get_or_insert(e);
                type_text(resolve, t)?
            }
        }),
    };

    let (kind, resource_ty) = match &f.kind {
        FunctionKind::Freestanding | FunctionKind::AsyncFreestanding => {
            (FuncKind::Freestanding, None)
        }
        FunctionKind::Constructor(r) => (FuncKind::Constructor, Some(*r)),
        FunctionKind::Method(r) | FunctionKind::AsyncMethod(r) => (FuncKind::Method, Some(*r)),
        FunctionKind::Static(r) | FunctionKind::AsyncStatic(r) => (FuncKind::Static, Some(*r)),
        // unsupported kinds, see `unsupported_kind`
        _ => (FuncKind::Freestanding, None),
    };
    let unsupported_kind = match &f.kind {
        FunctionKind::Freestanding
        | FunctionKind::Constructor(_)
        | FunctionKind::Method(_)
        | FunctionKind::Static(_)
        | FunctionKind::AsyncFreestanding
        | FunctionKind::AsyncMethod(_)
        | FunctionKind::AsyncStatic(_) => None,
        _ => Some("property getters and setters are not supported yet"),
    };
    let is_async = matches!(
        f.kind,
        FunctionKind::AsyncFreestanding
            | FunctionKind::AsyncMethod(_)
            | FunctionKind::AsyncStatic(_)
    );
    let resource = match resource_ty {
        Some(r) => Some(conv.resource(r).map_err(CompileError::new)?),
        None => None,
    };
    let sig = match (unsupported_kind, failure) {
        (Some(why), _) => Err(why.to_owned()),
        (None, Some(e)) => Err(e),
        (None, None) => Ok(Signature {
            params: converted,
            result: result_ty,
        }),
    };

    let decl = FuncDecl {
        iface: iface.map(str::to_owned),
        name: f.name.clone(),
        kind,
        resource,
        is_async,
        sig,
    };
    let info = FuncInfo {
        key: decl.key(),
        iface: decl.iface.clone(),
        func: decl.name.clone(),
        params: params_info,
        result: result_info,
        docs: f.docs.contents.clone().unwrap_or_default(),
        supported: decl.sig.is_ok(),
        unsupported_reason: decl.sig.as_ref().err().cloned(),
        resource: decl.resource.as_ref().map(|r| r.key.clone()),
        kind: decl.kind.as_str(),
        is_async,
    };
    Ok((decl, info))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CoreSig, canon_sig};
    use wasm_encoder::ValType;
    use wit_parser::abi::{AbiVariant, WasmType};
    use wit_parser::{SizeAlign, WorldItem};

    const WIT: &str = "package a:b;
interface t {
  record point { x: s32, y: s32 }
  record mixed { a: u8, b: u64, c: string, d: f32, e: list<u16>, f: option<point> }
  variant shape { circle(f64), rect(point), named(string), unit, big(tuple<u8, u8, u8>), wide(s64), f(f32) }
  variant narrow { a(u8), b(f32), c(char) }
  enum color { red, green, blue }
  flags perms { read, write, exec }
  flags many { a, b, c, d, e, f, g, h, i }
}
world w {
  use t.{point, mixed, shape, narrow, color, perms, many};
  export f1: func(a: mixed, b: shape, c: narrow) -> result<mixed, string>;
  export f2: func(a: u8, b: s16, c: f32, d: char, e: bool) -> tuple<u8, u64>;
  export f3: func(a0: u32, a1: u32, a2: u32, a3: u32, a4: u32, a5: u32, a6: u32, a7: u32, a8: u32, a9: u32, a10: u32, a11: u32, a12: u32, a13: u32, a14: u32, a15: u32, a16: u32) -> string;
  export f4: func(a: list<shape>, b: option<narrow>) -> list<mixed>;
  export f5: func(a: color, b: perms, c: many) -> result<_, color>;
  export f6: func(a: result<u64, f32>, b: result<f32, u64>, c: result) -> option<result<shape, narrow>>;
  export f7: func(a: string, b: string, c: string, d: string, e: string, f: string, g: string, h: string, i: string) -> point;
  export f8: func() -> narrow;
  export f9: func(p: tuple<string, u32, list<u8>>) -> tuple<string, u32>;
}";

    fn wt(t: WasmType) -> ValType {
        match t {
            WasmType::I32 | WasmType::Pointer | WasmType::Length => ValType::I32,
            WasmType::I64 | WasmType::PointerOrI64 => ValType::I64,
            WasmType::F32 => ValType::F32,
            WasmType::F64 => ValType::F64,
        }
    }

    /// Our canonical ABI computations agree with `wit-parser`'s.
    #[test]
    fn abi_matches_wit_parser() {
        let resolve = load_resolve(&[Source::wit("w.wit", WIT)]).unwrap();
        let (_, id) = &worlds(&resolve)[0];
        let world = World::new(&resolve, *id).unwrap();
        let mut sa = SizeAlign::default();
        sa.fill(&resolve).unwrap();
        let mut checked = 0;
        for (_, item) in &resolve.worlds[*id].exports {
            let WorldItem::Function(f) = item else {
                continue;
            };
            let decl = world.exports.iter().find(|d| d.name == f.name).unwrap();
            let sig = decl.sig.as_ref().unwrap();
            let params: Vec<_> = sig.params.iter().map(|(_, t)| t.clone()).collect();
            for (import, variant) in [
                (true, AbiVariant::GuestImport),
                (false, AbiVariant::GuestExport),
            ] {
                let ours: CoreSig = canon_sig(&params, sig.result.as_ref(), import);
                let theirs = resolve.wasm_signature(variant, f);
                let t_params: Vec<_> = theirs.params.iter().map(|t| wt(*t)).collect();
                let t_results: Vec<_> = theirs.results.iter().map(|t| wt(*t)).collect();
                assert_eq!(ours.params, t_params, "{} params", f.name);
                assert_eq!(ours.results, t_results, "{} results", f.name);
                assert_eq!(ours.indirect_params, theirs.indirect_params, "{}", f.name);
                assert_eq!(ours.retptr, theirs.retptr, "{}", f.name);
                checked += 1;
            }
            // sizes and alignments of every parameter and result
            for (p, (_, ty)) in f.params.iter().zip(&sig.params) {
                assert_eq!(
                    ty.size_align(),
                    (
                        sa.size(&p.ty).size_wasm32() as u32,
                        sa.align(&p.ty).align_wasm32() as u32
                    ),
                    "{} {ty}",
                    f.name
                );
            }
            if let (Some(t), Some(ty)) = (&f.result, &sig.result) {
                assert_eq!(
                    ty.size_align(),
                    (
                        sa.size(t).size_wasm32() as u32,
                        sa.align(t).align_wasm32() as u32
                    ),
                    "{} {ty}",
                    f.name
                );
            }
        }
        assert_eq!(checked, 18);
    }
}

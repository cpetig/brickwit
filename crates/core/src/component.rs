//! WIT handling and componentization of the core module.

use crate::analysis::FuncInfo;
use crate::error::{CompileError, Result};
use crate::ir::{FuncDecl, Signature, Ty};
use crate::project::{Source, SourceKind, decode_base64};
use wit_component::{
    ComponentEncoder, DecodedWasm, StringEncoding, WitPrinter, decode, embed_component_metadata,
};
use wit_parser::{
    FunctionKind, Resolve, Type, TypeDefKind, UnresolvedPackageGroup, WorldId, WorldItem,
};

fn wit_err(source: &str, e: impl std::fmt::Display) -> CompileError {
    CompileError::new(format!("{source}: {e:#}"))
}

/// Builds one [`Resolve`] from all sources. `.wasm` sources are decoded and merged
/// first; `.wit` sources may depend on each other (and on the wasm packages) in any order.
pub fn load_resolve(sources: &[Source]) -> Result<Resolve> {
    let mut resolve = Resolve::default();
    let mut groups = Vec::new();
    for s in sources {
        match &s.kind {
            SourceKind::Wasm { base64 } => {
                let bytes = decode_base64(base64).map_err(|e| wit_err(&s.name, e))?;
                let decoded = decode(&bytes).map_err(|e| wit_err(&s.name, e))?;
                let (DecodedWasm::Component(r, _) | DecodedWasm::WitPackage(r, _)) = decoded;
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

/// All named worlds as `(qualified id, id)`.
pub fn worlds(resolve: &Resolve) -> Vec<(String, WorldId)> {
    resolve
        .worlds
        .iter()
        .filter_map(|(id, w)| {
            let pkg = &resolve.packages[w.package?];
            let mut name = format!("{}:{}/{}", pkg.name.namespace, pkg.name.name, w.name);
            if let Some(v) = &pkg.name.version {
                name.push_str(&format!("@{v}"));
            }
            Some((name, id))
        })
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
        };
        let world = &resolve.worlds[id];
        for (is_export, items) in [(true, &world.exports), (false, &world.imports)] {
            for (key, item) in items {
                let iface_name = resolve.name_world_key(key);
                match item {
                    WorldItem::Function(f) => w.add(is_export, None, f)?,
                    WorldItem::Interface { id, .. } => {
                        for f in resolve.interfaces[*id].functions.values() {
                            w.add(is_export, Some(&iface_name), f)?;
                        }
                    }
                    WorldItem::Type { .. } => {}
                }
            }
        }
        Ok(w)
    }

    fn add(
        &mut self,
        is_export: bool,
        iface: Option<&str>,
        f: &wit_parser::Function,
    ) -> Result<()> {
        let (decl, info) = describe(self.resolve, iface, f)?;
        if is_export {
            self.exports.push(decl);
            self.export_info.push(info);
        } else {
            self.imports.push(decl);
            self.import_info.push(info);
        }
        Ok(())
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

/// The primitive a type stands for (following aliases), if it is one we support.
fn primitive(resolve: &Resolve, t: &Type) -> Option<Ty> {
    Some(match t {
        Type::Bool => Ty::Bool,
        Type::S32 => Ty::S32,
        Type::S64 => Ty::S64,
        Type::U32 => Ty::U32,
        Type::U64 => Ty::U64,
        Type::F32 => Ty::F32,
        Type::F64 => Ty::F64,
        Type::Id(id) => match &resolve.types[*id].kind {
            TypeDefKind::Type(inner) => return primitive(resolve, inner),
            _ => return None,
        },
        _ => return None,
    })
}

fn describe(
    resolve: &Resolve,
    iface: Option<&str>,
    f: &wit_parser::Function,
) -> Result<(FuncDecl, FuncInfo)> {
    let result = f.result.as_ref();
    let tys: Vec<&Type> = f.params.iter().map(|p| &p.ty).chain(result).collect();

    let sig = match f.kind {
        FunctionKind::Freestanding => tys
            .iter()
            .find(|t| primitive(resolve, t).is_none())
            .map_or(Ok(()), |t| {
                Err(format!(
                    "type `{}` not supported yet",
                    type_text(resolve, t).unwrap_or_default()
                ))
            })
            .map(|()| Signature {
                params: f
                    .params
                    .iter()
                    .map(|p| (p.name.clone(), primitive(resolve, &p.ty).unwrap()))
                    .collect(),
                result: result.map(|t| primitive(resolve, t).unwrap()),
            }),
        FunctionKind::AsyncFreestanding => Err("async functions not supported yet".to_owned()),
        _ => Err("resource methods not supported yet".to_owned()),
    };

    let decl = FuncDecl {
        iface: iface.map(str::to_owned),
        name: f.name.clone(),
        sig,
    };
    let info = FuncInfo {
        key: decl.key(),
        iface: decl.iface.clone(),
        func: decl.name.clone(),
        params: f
            .params
            .iter()
            .map(|p| {
                Ok(crate::analysis::ParamInfo {
                    name: p.name.clone(),
                    ty: type_text(resolve, &p.ty)?,
                })
            })
            .collect::<Result<_>>()?,
        result: result.map(|t| type_text(resolve, t)).transpose()?,
        docs: f.docs.contents.clone().unwrap_or_default(),
        supported: decl.sig.is_ok(),
        unsupported_reason: decl.sig.as_ref().err().cloned(),
    };
    Ok((decl, info))
}

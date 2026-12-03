//! [`analyze`]: what the app needs to know about a project's WIT sources.

use crate::blocks;
use crate::component::{self, World};
use crate::error::{CompileError, Result};
use crate::project::{Project, SourceKind};
use crate::types::{Named, Ty, TypeDef};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use wit_component::WitPrinter;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Analysis {
    /// Qualified ids of all worlds in all sources.
    pub worlds: Vec<String>,
    /// The selected world (`None` if the project's choice is empty or invalid and there is
    /// not exactly one world).
    pub world: Option<String>,
    pub exports: Vec<FuncInfo>,
    pub imports: Vec<FuncInfo>,
    /// Blockly toolbox JSON (`categoryToolbox`).
    pub toolbox: Value,
    /// Pretty-printed WIT per package id, for display.
    pub wit_text: BTreeMap<String, String>,
    /// Named types reachable from the world, by type key.
    pub types: BTreeMap<String, TypeInfo>,
    /// Suggested types for the variable type picker (type keys).
    pub variable_types: Vec<String>,
    /// Per imported interface id: names of the `wasm` sources exporting that interface
    /// (same id, so the same version). Every imported interface has an entry.
    pub bindable: BTreeMap<String, Vec<String>>,
}

/// A named type for display and block generation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TypeInfo {
    Record {
        name: String,
        fields: Vec<FieldInfo>,
        docs: String,
    },
    Variant {
        name: String,
        cases: Vec<FieldInfo>,
        docs: String,
    },
    Enum {
        name: String,
        cases: Vec<String>,
        docs: String,
    },
    Flags {
        name: String,
        flags: Vec<String>,
        docs: String,
    },
    /// A resource; the lists hold `FuncInfo` keys.
    Resource {
        name: String,
        docs: String,
        /// The designed world exports the interface defining it.
        exported: bool,
        constructor: Option<String>,
        methods: Vec<String>,
        statics: Vec<String>,
        /// Configured state type key (exported resources only; `None` until chosen).
        state: Option<String>,
    },
}

/// A record field or variant case (`type` is `None` for payload-less cases).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldInfo {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Option<String>,
}

impl TypeInfo {
    fn of(n: &Named) -> TypeInfo {
        let field = |name: &String, ty: Option<&Ty>| FieldInfo {
            name: name.clone(),
            ty: ty.map(Ty::key),
        };
        let (name, docs) = (n.name.clone(), n.docs.clone());
        match &n.def {
            TypeDef::Record(fs) => TypeInfo::Record {
                name,
                fields: fs.iter().map(|(n, t)| field(n, Some(t))).collect(),
                docs,
            },
            TypeDef::Variant(cs) => TypeInfo::Variant {
                name,
                cases: cs.iter().map(|(n, t)| field(n, t.as_ref())).collect(),
                docs,
            },
            TypeDef::Enum(cases) => TypeInfo::Enum {
                name,
                cases: cases.clone(),
                docs,
            },
            TypeDef::Flags(flags) => TypeInfo::Flags {
                name,
                flags: flags.clone(),
                docs,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FuncInfo {
    /// Export key (`calc`, `ns:pkg/iface@ver#calc`) or import key (`func`, `iface#func`).
    pub key: String,
    pub iface: Option<String>,
    pub func: String,
    pub params: Vec<ParamInfo>,
    pub result: Option<String>,
    pub docs: String,
    pub supported: bool,
    pub unsupported_reason: Option<String>,
    /// Resource key for constructors, methods and static functions.
    pub resource: Option<String>,
    /// `freestanding`, `constructor`, `method` or `static`.
    pub kind: &'static str,
    /// Declared `async func`.
    #[serde(rename = "async")]
    pub is_async: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParamInfo {
    pub name: String,
    /// WIT type as text.
    #[serde(rename = "type")]
    pub ty: String,
}

/// Analyzes the WIT sources and selected world of `project` (workspaces are ignored).
pub fn analyze(project: &Project) -> Result<Analysis> {
    let resolve = component::load_resolve(&project.sources)?;
    let worlds = component::worlds(&resolve);

    let mut wit_text = BTreeMap::new();
    for (id, pkg) in &resolve.packages {
        let mut printer = WitPrinter::default();
        printer
            .print(&resolve, id, &[])
            .map_err(|e| CompileError::new(format!("cannot print WIT: {e:#}")))?;
        wit_text.insert(pkg.name.to_string(), String::from(printer.output));
    }

    let selected = component::select_world(&worlds, &project.world);
    let mut types = BTreeMap::new();
    let mut variable_types: Vec<String> = [
        "bool", "s8", "u8", "s16", "u16", "s32", "u32", "s64", "u64", "f32", "f64", "char",
        "string",
    ]
    .map(String::from)
    .to_vec();
    let mut bindable = BTreeMap::new();
    let (exports, imports, toolbox) = match &selected {
        Some((_, id)) => {
            let w = World::new(&resolve, *id)?;
            for (key, n) in &w.types.named {
                types.insert(key.clone(), TypeInfo::of(n));
                variable_types.push(key.clone());
            }
            for d in &w.resources {
                types.insert(
                    d.ty.key.clone(),
                    TypeInfo::Resource {
                        name: d.ty.name.clone(),
                        docs: d.ty.docs.clone(),
                        exported: d.exported,
                        constructor: d.constructor.clone(),
                        methods: d.methods.clone(),
                        statics: d.statics.clone(),
                        state: d
                            .exported
                            .then(|| project.resource_state.get(&d.ty.key))
                            .flatten()
                            .filter(|t| !t.trim().is_empty())
                            .cloned(),
                    },
                );
                variable_types.push(d.ty.key.clone());
            }
            for t in w.signature_types() {
                if matches!(t, Ty::Borrow(_)) {
                    continue;
                }
                let key = t.key();
                if !variable_types.contains(&key) {
                    variable_types.push(key);
                }
            }
            // Streams and futures (also nested ones) with their writable ends.
            for key in w.types.anchors.keys() {
                let Ok(t) = w.types.parse(key) else { continue };
                let writer = match &t {
                    Ty::Stream(p) => Ty::StreamWriter(p.clone()),
                    Ty::Future(p) => Ty::FutureWriter(p.clone()),
                    _ => continue,
                };
                for k in [t.key(), writer.key()] {
                    if !variable_types.contains(&k) {
                        variable_types.push(k);
                    }
                }
            }
            for f in &w.import_info {
                if let Some(iface) = &f.iface {
                    bindable.entry(iface.clone()).or_insert_with(Vec::new);
                }
            }
            for s in &project.sources {
                let SourceKind::Wasm { base64 } = &s.kind else {
                    continue;
                };
                for iface in component::wasm_exports(base64) {
                    if let Some(list) = bindable.get_mut(&iface) {
                        list.push(s.name.clone());
                    }
                }
            }
            let toolbox = blocks::toolbox(&w);
            (w.export_info, w.import_info, toolbox)
        }
        None => (Vec::new(), Vec::new(), blocks::toolbox_empty()),
    };
    Ok(Analysis {
        worlds: worlds.into_iter().map(|(n, _)| n).collect(),
        world: selected.map(|(n, _)| n),
        toolbox,
        exports,
        imports,
        wit_text,
        types,
        variable_types,
        bindable,
    })
}

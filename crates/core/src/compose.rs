//! Composition of the compiled component with wasm sources bound to its imports
//! (via the `wac-graph` crate).

use crate::error::{CompileError, Result};
use crate::project::{Project, SourceKind, decode_base64};
use std::collections::{BTreeMap, HashSet};
use wac_graph::types::{ItemKind, Package};
use wac_graph::{CompositionGraph, EncodeOptions, NodeId, PackageId};

fn err(what: &str, e: impl Into<anyhow::Error>) -> CompileError {
    CompileError::new(format!("composition failed: {what}: {:#}", e.into()))
}

struct Composer<'a> {
    graph: CompositionGraph,
    bindings: &'a BTreeMap<String, String>,
    /// Registered wasm sources by source name.
    packages: BTreeMap<String, PackageId>,
    /// Instantiated wasm sources.
    instances: BTreeMap<String, NodeId>,
    visiting: HashSet<String>,
    /// Bound interfaces (name, provider export) that the composed component re-exports,
    /// see [`Composer::bind_type_imports`].
    reexports: Vec<(String, NodeId)>,
}

impl Composer<'_> {
    fn imports(&self, pkg: PackageId) -> Vec<String> {
        self.graph.types()[self.graph[pkg].ty()]
            .imports
            .keys()
            .cloned()
            .collect()
    }

    /// Type imports of `pkg` (a world-level `use` of an interface's type, which
    /// `wit-component` encodes as `(import "name" (type (eq ..)))`) that name a type
    /// exported by one of the `provided` instances (interface imports that got bound).
    /// wac does not connect them by itself, which fails validation for resources.
    ///
    /// Returns the providers whose type was bound. A component can only export functions
    /// that mention such a resource type if the resource is named in its exports, so the
    /// composed component re-exports those interfaces (next to its own exports).
    fn bind_type_imports(
        &mut self,
        instance: NodeId,
        pkg: PackageId,
        provided: &[(String, NodeId)],
    ) -> Vec<(String, NodeId)> {
        let types = self.graph.types();
        let imports = &types[self.graph[pkg].ty()].imports;
        let mut todo = Vec::new();
        for (name, kind) in imports {
            if !matches!(kind, ItemKind::Type(_)) {
                continue;
            }
            for (iface, node) in provided {
                let ItemKind::Instance(i) = self.graph[*node].item_kind() else {
                    continue;
                };
                if matches!(types[i].exports.get(name), Some(ItemKind::Type(_))) {
                    todo.push((name.clone(), *node, iface.clone()));
                    break;
                }
            }
        }
        let mut bound = Vec::new();
        for (name, provider, iface) in todo {
            if let Ok(alias) = self.graph.alias_instance_export(provider, &name) {
                // best effort: types that do not match stay imports
                let set = self
                    .graph
                    .set_instantiation_argument(instance, &name, alias);
                if set.is_ok() && !bound.iter().any(|(i, _)| *i == iface) {
                    bound.push((iface, provider));
                }
            }
        }
        bound
    }

    /// Instantiates `pkg`, plugging in bound sources for its imports. Imports without a
    /// binding are left for wac to import into the composed component.
    fn instantiate(&mut self, name: &str, pkg: PackageId) -> Result<NodeId> {
        let instance = self.graph.instantiate(pkg);
        let mut provided = Vec::new();
        for import in self.imports(pkg) {
            let Some(source) = self.bindings.get(&import) else {
                continue;
            };
            let source = source.clone();
            let provider = self.source_instance(&source)?;
            let exported = self.graph.types()[self.graph[self.packages[&source]].ty()]
                .exports
                .contains_key(&import);
            if !exported {
                return Err(CompileError::new(format!(
                    "'{source}' (bound to '{import}'{}) does not export '{import}'",
                    if name == "main" {
                        ""
                    } else {
                        " for a dependency"
                    }
                )));
            }
            let export = self
                .graph
                .alias_instance_export(provider, &import)
                .map_err(|e| err(&import, e))?;
            self.graph
                .set_instantiation_argument(instance, &import, export)
                .map_err(|e| {
                    CompileError::new(format!(
                        "'{source}' cannot be bound to import '{import}': {:#}",
                        anyhow::Error::from(e)
                    ))
                })?;
            provided.push((import, export));
        }
        let bound = self.bind_type_imports(instance, pkg, &provided);
        if name == "main" {
            self.reexports = bound;
        }
        Ok(instance)
    }

    fn source_instance(&mut self, source: &str) -> Result<NodeId> {
        if let Some(i) = self.instances.get(source) {
            return Ok(*i);
        }
        if !self.visiting.insert(source.to_owned()) {
            return Err(CompileError::new(format!(
                "bindings form a cycle through '{source}'"
            )));
        }
        let pkg = self.packages[source];
        let instance = self.instantiate(source, pkg)?;
        self.visiting.remove(source);
        self.instances.insert(source.to_owned(), instance);
        Ok(instance)
    }
}

/// Composes `main` (the compiled component) with the sources named in
/// `project.bindings`.
pub fn compose(main: &[u8], project: &Project) -> Result<Vec<u8>> {
    let mut graph = CompositionGraph::new();
    let main_pkg = Package::from_bytes("cm:main", None, main.to_vec(), graph.types_mut())
        .map_err(|e| err("compiled component", e))
        .and_then(|p| {
            graph
                .register_package(p)
                .map_err(|e| err("compiled component", e))
        })?;

    let mut packages = BTreeMap::new();
    for (iface, source) in &project.bindings {
        if packages.contains_key(source) {
            continue;
        }
        let bytes = project
            .sources
            .iter()
            .find(|s| &s.name == source)
            .and_then(|s| match &s.kind {
                SourceKind::Wasm { base64 } => Some(decode_base64(base64)),
                SourceKind::Wit { .. } => None,
            })
            .ok_or_else(|| {
                CompileError::new(format!(
                    "'{iface}' is bound to '{source}', which is no wasm source of the project"
                ))
            })?
            .map_err(|e| CompileError::new(format!("{source}: {e}")))?;
        let name = format!("cm:source{}", packages.len());
        let pkg = Package::from_bytes(&name, None, bytes, graph.types_mut())
            .and_then(|p| graph.register_package(p).map_err(Into::into))
            .map_err(|e| err(source, e))?;
        packages.insert(source.clone(), pkg);
    }

    let mut c = Composer {
        graph,
        bindings: &project.bindings,
        packages,
        instances: BTreeMap::new(),
        visiting: HashSet::new(),
        reexports: Vec::new(),
    };
    let main_instance = c.instantiate("main", main_pkg)?;

    for (name, node) in std::mem::take(&mut c.reexports) {
        // exported first; a name clash with another export just skips the re-export
        let _ = c.graph.export(node, &name);
    }
    let exports: Vec<String> = c.graph.types()[c.graph[main_pkg].ty()]
        .exports
        .keys()
        .cloned()
        .collect();
    for name in exports {
        let node = c
            .graph
            .alias_instance_export(main_instance, &name)
            .map_err(|e| err(&name, e))?;
        c.graph.export(node, &name).map_err(|e| err(&name, e))?;
    }
    c.graph
        .encode(EncodeOptions::default())
        .map_err(|e| err("encoding", e))
}

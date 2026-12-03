//! `brickwit-core`: compiles Blockly workspaces into a WebAssembly component.
//!
//! Pipeline: WIT sources ([`project`], [`component`]) + Blockly JSON ([`blockly`]) ->
//! typed IR ([`ir`], via [`typeck`]) -> core wasm ([`codegen`]) -> component.
//! [`analyze`] reports what a project's WIT offers (including the Blockly toolbox,
//! see [`blocks`]).

pub mod analysis;
pub mod blockly;
pub mod blocks;
pub mod codegen;
pub mod component;
pub mod compose;
pub mod error;
pub mod ir;
#[cfg(feature = "wasm-bindgen")]
pub mod js;
pub mod notebook;
pub mod project;
pub mod typeck;
pub mod types;

pub use analysis::{Analysis, FuncInfo, ParamInfo, analyze};
pub use error::CompileError;
pub use notebook::{Cell, CellAnalysis, Notebook, analyze_cell, compile_cell};
pub use project::{Project, Source, SourceKind};

use component::World;
use std::collections::{BTreeMap, HashSet};

/// Compiles the workspaces of `project` (one per export key) into a component for its world.
pub fn compile_project(project: &Project) -> Result<Vec<u8>, CompileError> {
    let resolve = component::load_resolve(&project.sources)?;
    let worlds = component::worlds(&resolve);
    let (_, id) = component::select_world(&worlds, &project.world)
        .ok_or_else(|| CompileError::new("no world selected"))?;
    let world = World::new(&resolve, id)?;

    // Workspaces for keys that are no export are ignored.
    let workspaces = world
        .exports
        .iter()
        .filter_map(|d| project.workspaces.get(&d.key()))
        .map(|v| {
            serde_json::from_value(v.clone())
                .map_err(|e| CompileError::new(format!("invalid workspace JSON: {e}")))
        })
        .collect::<Result<Vec<blockly::Workspace>, _>>()?;
    compile_workspaces_in(&world, &workspaces, &project.resource_state)
}

/// Compiles the project and composes the result with the wasm sources bound to its
/// imports (`project.bindings`: import interface id -> source name). Bound imports are
/// satisfied by the sources' exports (sources may in turn be bound to each other);
/// unbound imports stay imports of the composed component. With no bindings this is
/// [`compile_project`].
pub fn compose_project(project: &Project) -> Result<Vec<u8>, CompileError> {
    let component = compile_project(project)?;
    if project.bindings.is_empty() {
        return Ok(component);
    }
    compose::compose(&component, project)
}

/// Compiles one Blockly workspace per exported function into a component for `world`
/// (M1 interface: a single WIT source and a world name; see [`compile_project`]).
///
/// `wit` is WIT source text, `world` the world name, and each of `workspaces` the output of
/// `Blockly.serialization.workspaces.save` (JSON).
pub fn compile(wit: &str, world: &str, workspaces: &[&str]) -> Result<Vec<u8>, CompileError> {
    let parsed = workspaces
        .iter()
        .map(|w| {
            serde_json::from_str(w)
                .map_err(|e| CompileError::new(format!("invalid workspace JSON: {e}")))
        })
        .collect::<Result<Vec<blockly::Workspace>, _>>()?;
    compile_workspaces(wit, world, &parsed)
}

/// Like [`compile`], for already parsed workspaces.
pub fn compile_workspaces(
    wit: &str,
    world: &str,
    workspaces: &[blockly::Workspace],
) -> Result<Vec<u8>, CompileError> {
    let resolve = component::load_resolve(&[Source::wit("world.wit", wit)])?;
    let worlds = component::worlds(&resolve);
    let (_, id) = component::select_world(&worlds, world)
        .ok_or_else(|| CompileError::new(format!("world '{world}' not found")))?;
    compile_workspaces_in(&World::new(&resolve, id)?, workspaces, &BTreeMap::new())
}

fn compile_workspaces_in(
    world: &World,
    workspaces: &[blockly::Workspace],
    states: &BTreeMap<String, String>,
) -> Result<Vec<u8>, CompileError> {
    for d in &world.exports {
        if let Err(reason) = &d.sig {
            return Err(CompileError::new(format!(
                "export '{}' cannot be implemented: {reason}",
                d.key()
            )));
        }
    }

    let resources = world.module_resources(states)?;
    let funcs = workspaces
        .iter()
        .map(|ws| {
            typeck::check_workspace(ws, &world.exports, &world.imports, &world.types, &resources)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut seen = HashSet::new();
    for f in &funcs {
        if !seen.insert(f.key.as_str()) {
            return Err(CompileError::new(format!(
                "function '{}' is implemented more than once",
                f.key
            )));
        }
    }
    if let Some(missing) = world
        .exports
        .iter()
        .find(|d| !seen.contains(d.key().as_str()))
    {
        return Err(CompileError::new(format!(
            "no workspace implements exported function '{}'",
            missing.key()
        )));
    }

    world.encode(codegen::module(
        &funcs,
        &world.imports,
        &resources,
        &world.types,
    ))
}

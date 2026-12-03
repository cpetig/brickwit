//! `cmb-core`: compiles Blockly workspaces into a WebAssembly component.
//!
//! Pipeline: Blockly JSON ([`blockly`]) -> typed IR ([`ir`], via [`typeck`]) ->
//! core wasm ([`codegen`]) -> component ([`component`]).

pub mod blockly;
pub mod codegen;
pub mod component;
pub mod error;
pub mod ir;
pub mod typeck;

#[cfg(feature = "wasm-bindgen")]
mod js;

pub use error::CompileError;

use std::collections::HashSet;

/// Compiles one Blockly workspace per exported function into a component for `world`.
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
    let world = component::World::load(wit, world)?;

    let funcs = workspaces
        .iter()
        .map(|ws| typeck::check_workspace(ws, &world.exports))
        .collect::<Result<Vec<_>, _>>()?;

    let mut seen = HashSet::new();
    for f in &funcs {
        if !seen.insert(f.sig.name.as_str()) {
            return Err(CompileError::new(format!(
                "function '{}' is implemented more than once",
                f.sig.name
            )));
        }
    }
    if let Some(missing) = world
        .exports
        .iter()
        .find(|s| !seen.contains(s.name.as_str()))
    {
        return Err(CompileError::new(format!(
            "no workspace implements exported function '{}'",
            missing.name
        )));
    }

    world.encode(codegen::module(&funcs))
}

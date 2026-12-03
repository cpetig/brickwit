//! [`analyze`]: what the app needs to know about a project's WIT sources.

use crate::blocks;
use crate::component::{self, World};
use crate::error::{CompileError, Result};
use crate::project::Project;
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
    let (exports, imports) = match &selected {
        Some((_, id)) => {
            let w = World::new(&resolve, *id)?;
            (w.export_info, w.import_info)
        }
        None => (Vec::new(), Vec::new()),
    };
    Ok(Analysis {
        worlds: worlds.into_iter().map(|(n, _)| n).collect(),
        world: selected.map(|(n, _)| n),
        toolbox: blocks::toolbox(&imports),
        exports,
        imports,
        wit_text,
    })
}

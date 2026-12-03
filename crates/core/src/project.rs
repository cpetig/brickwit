//! The project model: the saved project file and the input of [`crate::analyze`] and
//! [`crate::compile_project`].

use crate::notebook::Notebook;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub sources: Vec<Source>,
    /// Qualified id (`ns:pkg/world@ver`) of the world to implement. Empty if not chosen yet.
    #[serde(default)]
    pub world: String,
    /// Blockly workspace JSON per export key. A `BTreeMap` keeps the file diff-friendly.
    #[serde(default)]
    pub workspaces: BTreeMap<String, Value>,
    /// Imported interface id (`ns:pkg/iface@ver`) -> name of the `wasm` source whose
    /// export implements it (see [`crate::compose_project`]).
    #[serde(default)]
    pub bindings: BTreeMap<String, String>,
    /// Exported resource key (`ns:pkg/iface#name`) -> type key of its state value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resource_state: BTreeMap<String, String>,
    /// The test notebook (see [`crate::notebook`]). Omitted from the file while empty.
    #[serde(default, skip_serializing_if = "Notebook::is_empty")]
    pub notebook: Notebook,
}

fn default_version() -> u32 {
    1
}

impl Default for Project {
    fn default() -> Self {
        Self {
            version: default_version(),
            sources: Vec::new(),
            world: String::new(),
            workspaces: BTreeMap::new(),
            bindings: BTreeMap::new(),
            resource_state: BTreeMap::new(),
            notebook: Notebook::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    #[serde(flatten)]
    pub kind: SourceKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SourceKind {
    /// WIT text of one package.
    Wit { text: String },
    /// A component (or WIT package encoded as wasm), standard base64.
    Wasm { base64: String },
}

impl Source {
    pub fn wit(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: SourceKind::Wit { text: text.into() },
        }
    }

    pub fn wasm(name: impl Into<String>, bytes: &[u8]) -> Self {
        Self {
            name: name.into(),
            kind: SourceKind::Wasm {
                base64: STANDARD.encode(bytes),
            },
        }
    }
}

pub(crate) fn decode_base64(s: &str) -> Result<Vec<u8>, base64::DecodeError> {
    STANDARD.decode(s.trim())
}

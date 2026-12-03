//! Serde model of the JSON produced by `Blockly.serialization.workspaces.save`.
//! Only the parts the compiler needs are modelled; everything else is ignored.

use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Default, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub blocks: BlockList,
    #[serde(default)]
    pub variables: Vec<Variable>,
}

#[derive(Debug, Default, Deserialize)]
pub struct BlockList {
    #[serde(default)]
    pub blocks: Vec<Block>,
}

#[derive(Debug, Deserialize)]
pub struct Variable {
    pub id: String,
    pub name: String,
    /// WIT primitive type name (`s32`, `f64`, ...).
    #[serde(rename = "type", default)]
    pub ty: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub fields: HashMap<String, Value>,
    #[serde(default)]
    pub inputs: HashMap<String, Input>,
    pub next: Option<Next>,
    #[serde(default)]
    pub extra_state: Value,
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub block: Option<Box<Block>>,
    pub shadow: Option<Box<Block>>,
}

#[derive(Debug, Deserialize)]
pub struct Next {
    pub block: Box<Block>,
}

impl Block {
    /// The block plugged into input `name`, if any (a real block wins over a shadow).
    pub fn input(&self, name: &str) -> Option<&Block> {
        let input = self.inputs.get(name)?;
        input.block.as_deref().or(input.shadow.as_deref())
    }

    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.get(name)
    }

    pub fn field_str(&self, name: &str) -> Option<&str> {
        self.field(name)?.as_str()
    }

    /// Id of the variable stored in a `VAR` field (`{"id": ...}`).
    pub fn field_var_id(&self, name: &str) -> Option<&str> {
        self.field(name)?.get("id")?.as_str()
    }

    /// Iterates over this block and the blocks chained after it via `next`.
    pub fn chain(&self) -> impl Iterator<Item = &Block> {
        std::iter::successors(Some(self), |b| b.next.as_ref().map(|n| &*n.block))
    }
}

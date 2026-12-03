use std::fmt;

/// A compilation failure. `block_id` is the Blockly block the error belongs to,
/// when there is one, so the UI can highlight it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub message: String,
    pub block_id: Option<String>,
}

impl CompileError {
    /// An error not tied to any block (bad WIT, bad JSON, ...).
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            block_id: None,
        }
    }

    /// An error attached to the block with the given id.
    pub fn at(block_id: &str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            block_id: Some(block_id.to_owned()),
        }
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.block_id {
            Some(id) => write!(f, "{} (block {id})", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for CompileError {}

pub type Result<T> = std::result::Result<T, CompileError>;

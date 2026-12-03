//! Generates the Blockly toolbox from the world's imports.

use crate::analysis::FuncInfo;
use serde_json::{Value, json};

/// Name of the category holding calls of world-level imported functions.
const WORLD_IMPORTS: &str = "World imports";

fn block(ty: &str) -> Value {
    json!({ "kind": "block", "type": ty })
}

fn category(name: &str, hue: u32, contents: Vec<Value>) -> Value {
    json!({ "kind": "category", "name": name, "colour": hue.to_string(), "contents": contents })
}

/// Stable hue (0..360) derived from a name (FNV-1a).
fn hue(name: &str) -> u32 {
    let h = name.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    h % 360
}

fn call_block(f: &FuncInfo) -> Value {
    json!({
        "kind": "block",
        "type": "cm_call",
        "extraState": { "iface": f.iface, "func": f.func },
    })
}

/// The `categoryToolbox` with the fixed categories followed by one category per
/// imported interface (world-level functions go to "World imports"). Only supported
/// functions get a block.
pub fn toolbox(imports: &[FuncInfo]) -> Value {
    let mut contents = vec![
        category(
            "Logic",
            210,
            [
                "controls_if",
                "logic_compare",
                "logic_operation",
                "logic_negate",
                "logic_boolean",
            ]
            .map(block)
            .to_vec(),
        ),
        category("Loops", 120, vec![block("controls_whileUntil")]),
        category(
            "Math",
            230,
            vec![
                json!({ "kind": "block", "type": "math_number", "fields": { "NUM": 0 } }),
                block("math_arithmetic"),
            ],
        ),
        json!({ "kind": "category", "name": "Variables", "custom": "CMB_TYPED_VARIABLES" }),
        category("Function", 290, vec![block("cm_param"), block("cm_return")]),
    ];

    // One category per interface, in order of first appearance.
    let mut groups: Vec<(&str, Vec<Value>)> = Vec::new();
    for f in imports.iter().filter(|f| f.supported) {
        let name = f.iface.as_deref().unwrap_or(WORLD_IMPORTS);
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some((_, blocks)) => blocks.push(call_block(f)),
            None => groups.push((name, vec![call_block(f)])),
        }
    }
    contents.extend(
        groups
            .into_iter()
            .map(|(name, blocks)| category(name, hue(name), blocks)),
    );
    json!({ "kind": "categoryToolbox", "contents": contents })
}

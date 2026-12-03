//! Generates the Blockly toolbox from the world's imports.

use crate::analysis::FuncInfo;
use crate::component::World;
use crate::types::{Ty, TypeDef};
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

/// A `cm_*` block with its `extraState`.
fn generic(ty: &str, extra: Value) -> Value {
    json!({ "kind": "block", "type": ty, "extraState": extra })
}

fn match_block(ty: &Ty, cases: &[String]) -> Value {
    let cases: Vec<Value> = cases
        .iter()
        .map(|c| json!({ "case": c, "var": null }))
        .collect();
    generic("cm_match", json!({ "type": ty.key(), "cases": cases }))
}

/// Blocks to construct, take apart and match a type (records, variants, enums, flags,
/// options, results).
fn type_blocks(ty: &Ty) -> Vec<Value> {
    let key = ty.key();
    let mut out = Vec::new();
    if let Some(names) = ty.field_names() {
        out.push(generic("cm_record", json!({ "type": key })));
        for f in names {
            out.push(generic("cm_field", json!({ "type": key, "field": f })));
        }
    } else if let Some(flags) = ty.flag_names() {
        out.push(generic("cm_flags", json!({ "type": key, "set": [] })));
        for f in flags {
            out.push(generic("cm_flags_has", json!({ "type": key, "flag": f })));
        }
    } else if let Some(cases) = ty.enum_cases() {
        for c in cases {
            out.push(generic("cm_variant", json!({ "type": key, "case": c })));
        }
        out.push(match_block(ty, cases));
    } else if let Some(cases) = ty.cases() {
        for (c, _) in &cases {
            out.push(generic("cm_variant", json!({ "type": key, "case": c })));
        }
        let names: Vec<String> = cases.into_iter().map(|(c, _)| c).collect();
        out.push(match_block(ty, &names));
    }
    out
}

/// Toolbox for a project without a selected world.
pub fn toolbox_empty() -> Value {
    json!({ "kind": "categoryToolbox", "contents": fixed_categories(&[], &[], &[]) })
}

/// The "Async" category: blocks for streams, futures and async functions. `handles` are
/// the stream and future types the world's functions mention (only those can be used).
fn async_category(handles: &[Ty]) -> Value {
    let mut contents = vec![
        block("cm_task_return"),
        block("cm_discard"),
        json!({ "kind": "block", "type": "controls_flow_statements", "fields": { "FLOW": "BREAK" } }),
        json!({ "kind": "block", "type": "controls_flow_statements", "fields": { "FLOW": "CONTINUE" } }),
    ];
    let mut news: Vec<Value> = handles
        .iter()
        .map(|t| {
            let ty = if matches!(t, Ty::Stream(_)) {
                "cm_stream_new"
            } else {
                "cm_future_new"
            };
            generic(ty, json!({ "type": t.key() }))
        })
        .collect();
    if !handles.iter().any(|t| matches!(t, Ty::Stream(_))) {
        news.push(generic("cm_stream_new", json!({ "type": "stream<u32>" })));
    }
    if !handles.iter().any(|t| matches!(t, Ty::Future(_))) {
        news.push(generic("cm_future_new", json!({ "type": "future<u32>" })));
    }
    contents.extend(news);
    contents.extend(
        [
            "cm_stream_write",
            "cm_stream_read",
            "cm_stream_for_each",
            "cm_future_write",
            "cm_future_read",
            "cm_close",
        ]
        .map(block),
    );
    contents.push(generic(
        "cm_select",
        json!({ "branches": [{ "var": null }, { "var": null }] }),
    ));
    category("Async", 300, contents)
}

/// The standard categories; `lists` / `tuples` are extra list / tuple types to offer,
/// `handles` the stream and future types of the world.
fn fixed_categories(lists: &[Ty], tuples: &[Ty], handles: &[Ty]) -> Vec<Value> {
    let mut list_blocks = vec![generic(
        "cm_list_create",
        json!({ "type": "list<s32>", "itemCount": 2 }),
    )];
    list_blocks.extend(lists.iter().map(|t| {
        let n = match t {
            Ty::FixedList(_, n) => *n,
            _ => 2,
        };
        generic("cm_list_create", json!({ "type": t.key(), "itemCount": n }))
    }));
    list_blocks.extend(["cm_list_length", "cm_list_get", "cm_list_append"].map(block));
    let mut tuple_blocks = vec![
        generic("cm_tuple", json!({ "type": "tuple<s32, s32>" })),
        generic(
            "cm_tuple_get",
            json!({ "type": "tuple<s32, s32>", "index": 0 }),
        ),
    ];
    for t in tuples {
        if let Ty::Tuple(items) = t {
            tuple_blocks.push(generic("cm_tuple", json!({ "type": t.key() })));
            for i in 0..items.len() {
                tuple_blocks.push(generic(
                    "cm_tuple_get",
                    json!({ "type": t.key(), "index": i }),
                ));
            }
        }
    }
    vec![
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
        category(
            "Loops",
            120,
            vec![
                block("controls_whileUntil"),
                block("cm_for_each"),
                json!({ "kind": "block", "type": "controls_flow_statements", "fields": { "FLOW": "BREAK" } }),
                json!({ "kind": "block", "type": "controls_flow_statements", "fields": { "FLOW": "CONTINUE" } }),
            ],
        ),
        category(
            "Math",
            230,
            vec![
                json!({ "kind": "block", "type": "math_number", "fields": { "NUM": 0 } }),
                block("math_arithmetic"),
            ],
        ),
        category(
            "Text",
            160,
            vec![
                json!({ "kind": "block", "type": "text", "fields": { "TEXT": "" } }),
                block("cm_text_join"),
                block("cm_text_length"),
                json!({ "kind": "block", "type": "cm_char", "fields": { "CHAR": "a" } }),
            ],
        ),
        category("Lists", 260, list_blocks),
        category("Tuples", 40, tuple_blocks),
        json!({ "kind": "category", "name": "Variables", "custom": "CMB_TYPED_VARIABLES" }),
        category("Function", 290, vec![block("cm_param"), block("cm_return")]),
        async_category(handles),
    ]
}

/// The `categoryToolbox`: the fixed categories, "Option & Result" for the option and
/// result types used in the world, then one category per interface (in order of first
/// appearance) with the calls of its imported functions followed by the blocks for its
/// named types. Types defined at world level go to "World types". Only supported
/// functions get a block.
pub fn toolbox(world: &World) -> Value {
    json!({ "kind": "categoryToolbox", "contents": build(world, &world.import_info, true) })
}

/// The toolbox of a notebook cell (`world` is the designed world): like [`toolbox`] but
/// without the "Function" category, with one "Component" category holding a `cm_call` per
/// supported export of the world (instead of the imports), "Cells" with a `cm_cell_ref`
/// per name in `cells`, and "Test" with `cm_assert`.
pub fn cell_toolbox(world: &World, cells: &[String]) -> Value {
    let mut contents = build(world, &world.export_info, false);
    contents.retain(|c| c["name"] != "Function");
    let calls: Vec<Value> = world
        .export_info
        .iter()
        .filter(|f| f.supported)
        .map(call_block)
        .collect();
    let mut extra = vec![category("Component", 330, calls)];
    if !cells.is_empty() {
        let refs = cells
            .iter()
            .map(|c| generic("cm_cell_ref", json!({ "cell": c })))
            .collect();
        extra.push(category("Cells", 180, refs));
    }
    extra.push(category(
        "Test",
        0,
        vec![json!({ "kind": "block", "type": "cm_assert", "fields": { "MSG": "" } })],
    ));
    // Right after "Variables"; the per-interface categories only hold type blocks here.
    let at = contents
        .iter()
        .position(|c| c["name"] == "Variables")
        .map_or(contents.len(), |i| i + 1);
    contents.splice(at..at, extra);
    json!({ "kind": "categoryToolbox", "contents": contents })
}

/// Categories of a toolbox; `calls` are the functions callable from the blocks, shown in
/// their interface's category if `group_calls`.
fn build(world: &World, calls: &[FuncInfo], group_calls: bool) -> Vec<Value> {
    let used = world.signature_types();
    let mut lists = Vec::new();
    let mut tuples = Vec::new();
    let mut variants = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for t in &used {
        t.walk(&mut |t| {
            if !seen.insert(t.key()) {
                return;
            }
            match t {
                Ty::List(_) | Ty::FixedList(..) => lists.push(t.clone()),
                Ty::Tuple(_) => tuples.push(t.clone()),
                Ty::Option(_) | Ty::Result(..) => variants.push(t.clone()),
                _ => {}
            }
        });
    }
    let handles: Vec<Ty> = world
        .types
        .anchors
        .keys()
        .filter_map(|k| world.types.parse(k).ok())
        .collect();
    let mut contents = fixed_categories(&lists, &tuples, &handles);
    if !variants.is_empty() {
        let blocks = variants.iter().flat_map(type_blocks).collect();
        contents.push(category("Option & Result", 20, blocks));
    }

    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    let mut group = |name: &str| -> usize {
        groups
            .iter()
            .position(|(n, _)| n == name)
            .unwrap_or_else(|| {
                groups.push((name.to_owned(), Vec::new()));
                groups.len() - 1
            })
    };
    let mut entries: Vec<(usize, Value)> = Vec::new();
    for f in calls.iter().filter(|f| f.supported && group_calls) {
        let name = f.iface.as_deref().unwrap_or(WORLD_IMPORTS);
        entries.push((group(name), call_block(f)));
    }
    for (key, n) in &world.types.named {
        let name = key
            .rsplit_once('#')
            .map_or("World types", |(iface, _)| iface);
        let ty = Ty::Named(n.clone());
        let blocks = match &n.def {
            TypeDef::Record(_) | TypeDef::Variant(_) | TypeDef::Enum(_) | TypeDef::Flags(_) => {
                type_blocks(&ty)
            }
        };
        let g = group(name);
        entries.extend(blocks.into_iter().map(|b| (g, b)));
    }
    // Resources: drop, and for ones the world implements the state blocks.
    for d in world.resources.iter().filter(|d| d.exported || group_calls) {
        let g = group(&d.ty.iface);
        let key = &d.ty.key;
        entries.push((g, generic("cm_resource_drop", json!({ "type": key }))));
        if d.exported && group_calls {
            for ty in [
                "cm_resource_new",
                "cm_resource_state",
                "cm_resource_set_state",
            ] {
                entries.push((g, generic(ty, json!({ "type": key }))));
            }
        }
    }
    for (g, b) in entries {
        groups[g].1.push(b);
    }
    contents.extend(
        groups
            .into_iter()
            .map(|(name, blocks)| category(&name, hue(&name), blocks)),
    );
    contents
}

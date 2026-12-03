//! Local-only acceptance check for M6 (ignored by default).
//!
//! Needs a directory (env `BRICKWIT_ACCEPT_DIR`) holding third-party binaries
//! `position-server3.wasm` and `com3.wasm` plus `replacement-{1,2,3}.wit` (WIT of the replacement). None of these are part
//! of the repository. The binaries are treated as untrusted: they are only parsed,
//! composed and run inside wasmtime.
//!
//! Builds a replacement of the position server out of blocks, checks that its world
//! matches the original, composes it with `com3.wasm` and runs `run` with guest- and
//! host-provided intervals.

mod common;

use brickwit_core::compile_project;
use common::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use wac_graph::types::Package;
use wac_graph::{CompositionGraph, EncodeOptions};
use wasmtime::component::{Linker, StreamReader, Val};

const INTERVALS: &str = "aptiv:wasm-helpers/intervals";
const DLT: &str = "aptiv:wasm-helpers/dlt";
const SWC: &str = "autosar:classic/swc-position-server";
const POS: &str = "autosar:classic/swc-position-server#position";
const SUMPRODUCT: &str = "autosar:classic/swc-position-server#sum-product";
const INSTANCE: &str = "autosar:classic/swc-position-server#instance";
const STATE: &str = "option<stream<autosar:classic/swc-position-server#position>>";

fn wit_sources(wit: &[String]) -> Vec<(&str, &str)> {
    const NAMES: [&str; 3] = ["helpers.wit", "classic.wit", "root.wit"];
    wit.iter()
        .zip(NAMES)
        .map(|(t, n)| (n, t.as_str()))
        .collect()
}

fn dir() -> Option<PathBuf> {
    std::env::var_os("BRICKWIT_ACCEPT_DIR").map(PathBuf::from)
}

fn rb(ty: &str, id: &str, res: &str, ins: Vec<(&str, Value)>) -> Value {
    bk(ty, id, Value::Null, ins, json!({ "type": res }))
}

fn server_project(wit: &[String]) -> brickwit_core::Project {
    let sf = |f: &str| format!("{SWC}#{f}");
    let ctor = workspace(
        &sf("[constructor]instance"),
        &[],
        vec![ret(
            "r",
            rb(
                "cm_resource_new",
                "new",
                INSTANCE,
                vec![("STATE", variant("none", STATE, "none", None))],
            ),
        )],
    );
    let set_position = workspace(
        &sf("[method]instance.set-position"),
        &[],
        vec![rb(
            "cm_resource_set_state",
            "set",
            INSTANCE,
            vec![
                ("HANDLE", param("s", "self")),
                ("VALUE", param("p", "position")),
            ],
        )],
    );
    let spos = format!("stream<{POS}>");
    let rtype = format!("stream<{SUMPRODUCT}>");
    let wtype = format!("stream-writer<{SUMPRODUCT}>");
    let pf = |id: &str, f: &str| field(id, POS, f, getv(&format!("{id}g"), "p"));
    let get_result = workspace(
        &sf("[method]instance.get-result"),
        &[
            ("r", "r", &rtype),
            ("w", "w", &wtype),
            ("o", "o", STATE),
            ("s", "s", &spos),
            ("p", "p", POS),
        ],
        vec![
            handle_new("new", &rtype, "r", "w"),
            task_ret("tr", Some(getv("gr", "r"))),
            setv(
                "so",
                "o",
                rb(
                    "cm_resource_state",
                    "st",
                    INSTANCE,
                    vec![("HANDLE", param("h", "self"))],
                ),
            ),
            matchb(
                "m",
                STATE,
                getv("go", "o"),
                vec![(
                    "some",
                    Some("s"),
                    sforeach(
                        "each",
                        Some("p"),
                        getv("gs", "s"),
                        discard(
                            "d",
                            swrite(
                                "sw",
                                getv("gw", "w"),
                                Some(record(
                                    "rec",
                                    SUMPRODUCT,
                                    vec![
                                        arith(
                                            "sum",
                                            "ADD",
                                            arith("sum1", "ADD", pf("fx", "x"), pf("fy", "y")),
                                            pf("fz", "z"),
                                        ),
                                        arith(
                                            "prod",
                                            "MULTIPLY",
                                            arith(
                                                "prod1",
                                                "MULTIPLY",
                                                pf("px", "x"),
                                                pf("py", "y"),
                                            ),
                                            pf("pz", "z"),
                                        ),
                                    ],
                                )),
                            ),
                        ),
                    ),
                )],
            ),
            close("cl", getv("gw2", "w")),
        ],
    );
    // every interval tick sends one log message
    let run = workspace(
        "run",
        &[("s", "s", "stream"), ("n", "n", "u32")],
        vec![
            setv(
                "sets",
                "s",
                call(
                    "ci",
                    Some(INTERVALS),
                    "create-interval",
                    vec![num("ns", 1000)],
                ),
            ),
            sforeach(
                "each",
                None,
                getv("gs", "s"),
                chain(vec![
                    setv(
                        "inc",
                        "n",
                        arith("add", "ADD", getv("gn", "n"), num("one", 1)),
                    ),
                    discard(
                        "dd",
                        call(
                            "log",
                            Some(DLT),
                            "send-log-message",
                            vec![
                                record(
                                    "info",
                                    "aptiv:wasm-helpers/dlt#log-info",
                                    vec![
                                        num("sess", 7),
                                        variant(
                                            "lvl",
                                            "aptiv:wasm-helpers/dlt#log-level",
                                            "info",
                                            None,
                                        ),
                                    ],
                                ),
                                lcreate("pl", "list<u8>", vec![num("b0", 1), num("b1", 2)]),
                            ],
                        ),
                    ),
                ]),
            ),
        ],
    );
    let mut p = project(
        &wit_sources(wit),
        "root:component/server",
        vec![ctor, set_position, get_result, run],
    );
    p.resource_state.insert(INSTANCE.into(), STATE.into());
    p
}

fn interval_provider(wit: &[String], ticks: u32) -> Vec<u8> {
    let ws = workspace(
        &format!("{INTERVALS}#create-interval"),
        &[
            ("r", "r", "stream"),
            ("w", "w", "stream-writer"),
            ("i", "i", "u32"),
        ],
        vec![
            handle_new("new", "stream", "r", "w"),
            task_ret("tr", Some(getv("gr", "r"))),
            whiles(
                "loop",
                cmp("lt", "LT", getv("gi", "i"), num("n", ticks as i64)),
                chain(vec![
                    discard("d", swrite("sw", getv("gw", "w"), None)),
                    setv(
                        "inc",
                        "i",
                        arith("add", "ADD", getv("gi2", "i"), num("one", 1)),
                    ),
                ]),
            ),
            close("cl", getv("gw2", "w")),
        ],
    );
    compile_project(&project(
        &wit_sources(wit),
        "root:component/interval-provider",
        vec![ws],
    ))
    .unwrap_or_else(|e| panic!("interval provider: {e}"))
}

fn interface_names(bytes: &[u8]) -> (Vec<String>, Vec<String>) {
    let decoded = wit_component::decode(bytes).expect("decodes");
    let resolve = decoded.resolve();
    let world = &resolve.worlds[decoded.resolve().worlds.iter().next_back().unwrap().0];
    let name = |k: &wit_parser::WorldKey| match k {
        wit_parser::WorldKey::Name(n) => n.clone(),
        wit_parser::WorldKey::Interface(i) => resolve.id_of(*i).unwrap_or_default(),
    };
    let mut i: Vec<_> = world.imports.keys().map(name).collect();
    let mut e: Vec<_> = world.exports.keys().map(name).collect();
    i.sort();
    e.sort();
    (i, e)
}

/// Wires `com` to `server` (and to guest-provided intervals, if given).
fn wire(server: &[u8], com: Option<&[u8]>, intervals: Option<&[u8]>) -> Vec<u8> {
    let mut g = CompositionGraph::new();
    let reg = |g: &mut CompositionGraph, name: &str, b: &[u8]| {
        let p = Package::from_bytes(name, None, b.to_vec(), g.types_mut()).unwrap();
        g.register_package(p).unwrap()
    };
    let sp = reg(&mut g, "cm:server", server);
    let si = g.instantiate(sp);
    let com = com.map(|c| {
        let cp = reg(&mut g, "cm:com", c);
        (cp, g.instantiate(cp))
    });
    if let Some(iv) = intervals {
        let ip = reg(&mut g, "cm:intervals", iv);
        let ii = g.instantiate(ip);
        for inst in std::iter::once(si).chain(com.map(|c| c.1)) {
            let a = g.alias_instance_export(ii, INTERVALS).unwrap();
            g.set_instantiation_argument(inst, INTERVALS, a).unwrap();
        }
    }
    let (cp, ci) = match com {
        Some((cp, ci)) => {
            let a = g.alias_instance_export(si, SWC).unwrap();
            g.set_instantiation_argument(ci, SWC, a).unwrap();
            (cp, ci)
        }
        None => {
            let sp2 = sp;
            (sp2, si)
        }
    };
    let exports: Vec<String> = g.types()[g[cp].ty()].exports.keys().cloned().collect();
    for name in exports {
        let n = g.alias_instance_export(ci, &name).unwrap();
        g.export(n, name).unwrap();
    }
    g.encode(EncodeOptions::default()).expect("composes")
}

fn host_setup(linker: &mut Linker<Log>, ticks: Option<usize>) {
    let mut dlt = linker.instance(DLT).unwrap();
    dlt.func_new("send-log-message", |mut s, _, args, results| {
        let Val::List(payload) = &args[1] else {
            panic!("{:?}", args[1])
        };
        s.data_mut()
            .push(format!("dlt {:?} {}", args[0], payload.len()));
        results[0] = ok_(None);
        Ok(())
    })
    .unwrap();
    if let Some(n) = ticks {
        let mut iv = linker.instance(INTERVALS).unwrap();
        iv.func_wrap_concurrent("create-interval", move |acc, (_ns,): (u64,)| {
            Box::pin(async move {
                let r = acc.with(|mut a| StreamReader::new(&mut a, vec![(); n]))?;
                Ok((r,))
            })
        })
        .unwrap();
    }
}

#[test]
#[ignore = "needs BRICKWIT_ACCEPT_DIR with the third-party binaries"]
fn replacement_of_the_position_server() {
    let Some(dir) = dir() else {
        eprintln!("BRICKWIT_ACCEPT_DIR not set");
        return;
    };
    let original = std::fs::read(dir.join("position-server3.wasm")).unwrap();
    let com = std::fs::read(dir.join("com3.wasm")).unwrap();
    let wit: Vec<String> = (1..=3)
        .map(|i| std::fs::read_to_string(dir.join(format!("replacement-{i}.wit"))).unwrap())
        .collect();

    let server = compile_project(&server_project(&wit)).unwrap_or_else(|e| panic!("{e}"));
    wasmtime::component::Component::new(&async_engine(), &server).expect("valid");
    // same world as the original
    assert_eq!(interface_names(&server), interface_names(&original));

    // standalone, intervals and dlt from the host
    let mut rt = ainstantiate(&server, |l| host_setup(l, Some(4)));
    rt.aok_unit("run");
    assert_eq!(
        rt.store
            .data()
            .iter()
            .filter(|l| l.starts_with("dlt "))
            .count(),
        4
    );

    // standalone with guest-provided intervals
    let provider = interval_provider(&wit, 3);
    let bytes = wire(&server, None, Some(&provider));
    let mut rt = ainstantiate(&bytes, |l| host_setup(l, None));
    rt.aok_unit("run");
    assert_eq!(
        rt.store
            .data()
            .iter()
            .filter(|l| l.starts_with("dlt "))
            .count(),
        3
    );

    // composed with com3 (guest-provided intervals), validated and run
    let composed = wire(&server, Some(&com), Some(&provider));
    wasmtime::component::Component::new(&async_engine(), &composed).expect("valid");
    let mut rt = ainstantiate(&composed, |l| host_setup(l, None));
    rt.aok_unit("run");
    eprintln!("guest intervals, dlt: {:?}", rt.store.data());

    // composed with com3, intervals from the host
    let composed = wire(&server, Some(&com), None);
    let mut rt = ainstantiate(&composed, |l| host_setup(l, Some(3)));
    rt.aok_unit("run");
    eprintln!("host intervals, dlt: {:?}", rt.store.data());
}

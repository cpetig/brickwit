//! M5: WIT resources (imported and exported), see docs/m5-spec.md.

mod common;

use brickwit_core::{
    Cell, Notebook, Project, Source, analyze, analyze_cell, compile_cell, compile_project,
    compose_project,
};
use common::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use wasmtime::component::{Linker, Resource, ResourceAny, ResourceType, Val};

const ACC_WIT: &str = "package dep:acc;
interface res {
  resource accumulator {
    constructor(start: s32);
    add: func(n: s32) -> s32;
    total: func() -> s32;
    zero: static func() -> accumulator;
  }
  sink: func(a: accumulator);
}";

const ACC: &str = "dep:acc/res#accumulator";

struct Acc;

thread_local! {
    /// State of the host's accumulators by rep.
    static ACCS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

fn new_acc(start: i32) -> u32 {
    ACCS.with(|a| {
        a.borrow_mut().push(start);
        a.borrow().len() as u32 - 1
    })
}

fn host_acc(linker: &mut wasmtime::component::Linker<Log>) {
    let mut i = linker.instance("dep:acc/res").unwrap();
    i.resource("accumulator", ResourceType::host::<Acc>(), |mut s, rep| {
        s.data_mut().push(format!("drop#{rep}"));
        Ok(())
    })
    .unwrap();
    i.func_wrap("[constructor]accumulator", |mut s, (start,): (i32,)| {
        let rep = new_acc(start);
        s.data_mut().push(format!("new#{rep}({start})"));
        Ok((Resource::<Acc>::new_own(rep),))
    })
    .unwrap();
    i.func_wrap(
        "[method]accumulator.add",
        |mut s, (this, n): (Resource<Acc>, i32)| {
            let rep = this.rep();
            s.data_mut().push(format!("add#{rep}({n})"));
            let t = ACCS.with(|a| {
                let mut a = a.borrow_mut();
                a[rep as usize] += n;
                a[rep as usize]
            });
            Ok((t,))
        },
    )
    .unwrap();
    i.func_wrap(
        "[method]accumulator.total",
        |_, (this,): (Resource<Acc>,)| Ok((ACCS.with(|a| a.borrow()[this.rep() as usize]),)),
    )
    .unwrap();
    i.func_wrap("[static]accumulator.zero", |mut s, ()| {
        let rep = new_acc(0);
        s.data_mut().push(format!("zero#{rep}"));
        Ok((Resource::<Acc>::new_own(rep),))
    })
    .unwrap();
    i.func_wrap("sink", |mut s, (a,): (Resource<Acc>,)| {
        s.data_mut().push(format!("sink#{}", a.rep()));
        Ok(())
    })
    .unwrap();
}

type Ws = Vec<(String, Value)>;

fn acc_call(id: &str, func: &str, args: Vec<Value>) -> Value {
    call(id, Some("dep:acc/res"), func, args)
}

/// A resource block (`cm_resource_*`) with `extraState.type`.
fn rb(ty: &str, id: &str, res: &str, ins: Vec<(&str, Value)>) -> Value {
    bk(ty, id, Value::Null, ins, json!({ "type": res }))
}

fn drop_(id: &str, res: &str, v: Value) -> Value {
    rb("cm_resource_drop", id, res, vec![("VALUE", v)])
}

fn imp_project(workspaces: Ws, world_wit: &str) -> Project {
    project(
        &[("acc.wit", ACC_WIT), ("demo.wit", world_wit)],
        "cm:imp/demo",
        workspaces,
    )
}

const IMP_WIT: &str = "package cm:imp;
world demo {
  use dep:acc/res.{accumulator};
  import dep:acc/res;
  export run: func(start: s32) -> s32;
  export run-static: func() -> s32;
  export make: func(start: s32) -> accumulator;
  export eat: func(a: accumulator) -> s32;
  export peek: func(a: borrow<accumulator>) -> s32;
  export peek-early: func(a: borrow<accumulator>, early: bool) -> s32;
  export touch: func(a: borrow<accumulator>);
}";

fn imp_workspaces() -> Ws {
    let ctor = |id: &str, arg: Value| acc_call(id, "[constructor]accumulator", vec![arg]);
    let total = |id: &str, h: Value| acc_call(id, "[method]accumulator.total", vec![h]);
    vec![
        // new, add (twice), total, drop
        workspace(
            "run",
            &[("a", "acc", ACC), ("t", "t", "s32")],
            vec![
                setv("s1", "a", ctor("c", param("p", "start"))),
                setv(
                    "s3",
                    "t",
                    acc_call(
                        "m1",
                        "[method]accumulator.add",
                        vec![getv("g1", "a"), num("n5", 5)],
                    ),
                ),
                setv(
                    "s4",
                    "t",
                    acc_call(
                        "m3",
                        "[method]accumulator.add",
                        vec![getv("g5", "a"), num("n7", 7)],
                    ),
                ),
                setv("s2", "t", total("m2", getv("g2", "a"))),
                drop_("d", ACC, getv("g3", "a")),
                ret("r", getv("g4", "t")),
            ],
        ),
        // static constructor, then moving the handle to the host (own passing)
        workspace(
            "run-static",
            &[("a", "acc", ACC)],
            vec![
                setv("s1", "a", acc_call("z", "[static]accumulator.zero", vec![])),
                acc_call("sk", "sink", vec![getv("g1", "a")]),
                ret("r", num("one", 1)),
            ],
        ),
        workspace("make", &[], vec![ret("r", ctor("c", param("p", "start")))]),
        // own param: read the total, then drop it
        workspace(
            "eat",
            &[("t", "t", "s32")],
            vec![
                setv("s", "t", total("m", param("p", "a"))),
                drop_("d", ACC, param("p2", "a")),
                ret("r", getv("g", "t")),
            ],
        ),
        // borrow param: passes straight to the method (borrow -> borrow)
        workspace("peek", &[], vec![ret("r", total("m", param("p", "a")))]),
        workspace(
            "peek-early",
            &[],
            vec![
                ifb("i", param("e", "early"), ret("r1", num("n1", -1)), None),
                ret("r2", total("m", param("p", "a"))),
            ],
        ),
        // no result: the borrow is dropped at the implicit end
        workspace(
            "touch",
            &[("t", "t", "s32")],
            vec![setv("s", "t", total("m", param("p", "a")))],
        ),
    ]
}

fn imp_bytes() -> Vec<u8> {
    compile_project(&imp_project(imp_workspaces(), IMP_WIT)).unwrap_or_else(|e| panic!("{e}"))
}

fn host_res(rt: &mut Rt, rep: u32) -> Val {
    let r = Resource::<Acc>::new_own(rep);
    Val::Resource(ResourceAny::try_from_resource(r, &mut rt.store).unwrap())
}

#[test]
fn imported_constructor_method_drop() {
    let mut rt = instantiate(&imp_bytes(), host_acc);
    let r = rt.ok("run", &[Val::S32(10)]);
    assert!(same(&r, &Val::S32(22)), "{r:?}");
    assert_eq!(
        rt.store.data(),
        &["new#0(10)", "add#0(5)", "add#0(7)", "drop#0"]
    );
}

#[test]
fn imported_static_and_own_move() {
    let mut rt = instantiate(&imp_bytes(), host_acc);
    let r = rt.ok("run-static", &[]);
    assert!(same(&r, &Val::S32(1)));
    // the handle was moved into `sink`: no drop by the component
    assert_eq!(rt.store.data(), &["zero#0", "sink#0"]);
}

#[test]
fn imported_own_result_and_param() {
    let mut rt = instantiate(&imp_bytes(), host_acc);
    let h = rt.ok("make", &[Val::S32(40)]);
    let Val::Resource(any) = &h else {
        panic!("{h:?}")
    };
    assert!(any.owned());
    // `eat` consumes the handle (own param) and drops it
    let r = rt.ok("eat", &[h]);
    assert!(same(&r, &Val::S32(40)));
    assert_eq!(rt.store.data(), &["new#0(40)", "drop#0"]);
}

#[test]
fn borrowed_params_of_imported_resources_are_dropped_before_return() {
    let mut rt = instantiate(&imp_bytes(), host_acc);
    let rep = new_acc(9);
    let h = host_res(&mut rt, rep);
    // plain return, early return, and falling off the end of a function without result:
    // each would trap ("borrow handles still remain at the end of the call") if the
    // generated code did not drop the borrowed handle.
    let r = rt.ok("peek", std::slice::from_ref(&h));
    assert!(same(&r, &Val::S32(9)));
    let r = rt.ok("peek-early", &[h.clone(), Val::Bool(true)]);
    assert!(same(&r, &Val::S32(-1)));
    let r = rt.ok("peek-early", &[h.clone(), Val::Bool(false)]);
    assert!(same(&r, &Val::S32(9)));
    assert!(
        rt.call("touch", std::slice::from_ref(&h))
            .unwrap()
            .is_none()
    );
    // the host still owns it: the borrow drops did not run the destructor
    assert!(
        rt.store.data().iter().all(|l| !l.starts_with("drop")),
        "{:?}",
        rt.store.data()
    );
}

#[test]
fn analysis_of_imported_resources() {
    let a = analyze(&imp_project(imp_workspaces(), IMP_WIT)).unwrap();
    let j = serde_json::to_value(&a).unwrap();
    let t = &j["types"][ACC];
    assert_eq!(t["kind"], "resource");
    assert_eq!(t["name"], "accumulator");
    assert_eq!(t["exported"], false);
    assert_eq!(t["constructor"], "dep:acc/res#[constructor]accumulator");
    assert_eq!(
        t["methods"],
        json!([
            "dep:acc/res#[method]accumulator.add",
            "dep:acc/res#[method]accumulator.total"
        ])
    );
    assert_eq!(
        t["statics"],
        json!(["dep:acc/res#[static]accumulator.zero"])
    );
    assert!(t["state"].is_null());
    let f = |key: &str| {
        j["imports"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .unwrap_or_else(|| panic!("{key}"))
    };
    let add = f("dep:acc/res#[method]accumulator.add");
    assert_eq!(add["kind"], "method");
    assert_eq!(add["resource"], ACC);
    assert_eq!(
        add["params"][0],
        json!({ "name": "self", "type": format!("borrow<{ACC}>") })
    );
    assert_eq!(add["supported"], true);
    let ctor = f("dep:acc/res#[constructor]accumulator");
    assert_eq!(ctor["kind"], "constructor");
    assert_eq!(ctor["result"], ACC);
    assert_eq!(f("dep:acc/res#[static]accumulator.zero")["kind"], "static");
    assert_eq!(f("dep:acc/res#sink")["kind"], "freestanding");
    assert!(f("dep:acc/res#sink")["resource"].is_null());
    let peek = j["exports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "peek")
        .unwrap();
    assert_eq!(peek["params"][0]["type"], format!("borrow<{ACC}>"));
    let vt = j["variable_types"].as_array().unwrap();
    assert!(vt.contains(&json!(ACC)));
    assert!(
        !vt.iter()
            .any(|v| v.as_str().unwrap().starts_with("borrow<"))
    );
    // toolbox: drop block in the interface category, calls with extraState
    let cats = j["toolbox"]["contents"].as_array().unwrap();
    let cat = cats.iter().find(|c| c["name"] == "dep:acc/res").unwrap();
    let blocks = cat["contents"].as_array().unwrap();
    assert!(
        blocks
            .iter()
            .any(|b| b["type"] == "cm_resource_drop" && b["extraState"]["type"] == ACC)
    );
    assert!(blocks.iter().any(|b| b["type"] == "cm_call"
        && b["extraState"]["func"] == "[method]accumulator.add"));
    assert!(!blocks.iter().any(|b| b["type"] == "cm_resource_new"));
}

// ---- errors ----

fn err_of(p: &Project) -> brickwit_core::CompileError {
    compile_project(p).unwrap_err()
}

#[test]
fn state_blocks_on_imported_resources_are_rejected() {
    let handle = || param("p", "a");
    let blocks = [
        (
            "peek",
            ret(
                "r",
                rb("cm_resource_state", "bad", ACC, vec![("HANDLE", handle())]),
            ),
        ),
        (
            "touch",
            rb(
                "cm_resource_set_state",
                "bad",
                ACC,
                vec![("HANDLE", handle()), ("VALUE", num("v", 1))],
            ),
        ),
        (
            "peek",
            ret(
                "r",
                rb("cm_resource_new", "bad", ACC, vec![("STATE", num("v", 1))]),
            ),
        ),
    ];
    for (export, body) in blocks {
        let mut all = imp_workspaces();
        all.retain(|(k, _)| k != export);
        all.push(workspace(export, &[], vec![body]));
        let e = err_of(&imp_project(all, IMP_WIT));
        assert_eq!(e.block_id.as_deref(), Some("bad"), "{e}");
        assert!(e.message.contains("imported"), "{e}");
    }
}

#[test]
fn handle_type_errors_carry_block_ids() {
    // an int where an own handle is expected
    let mut all = imp_workspaces();
    all.retain(|(k, _)| k != "peek");
    all.push(workspace(
        "peek",
        &[],
        vec![ret(
            "r",
            acc_call("m", "[method]accumulator.total", vec![num("n", 3)]),
        )],
    ));
    let e = err_of(&imp_project(all, IMP_WIT));
    assert_eq!(e.block_id.as_deref(), Some("n"), "{e}");
    // a borrowed handle cannot be dropped (needs own)
    let mut all = imp_workspaces();
    all.retain(|(k, _)| k != "touch");
    all.push(workspace(
        "touch",
        &[],
        vec![drop_("d", ACC, param("p", "a"))],
    ));
    let e = err_of(&imp_project(all, IMP_WIT));
    assert_eq!(e.block_id.as_deref(), Some("p"), "{e}");
    assert!(e.message.contains("borrow"), "{e}");
    // a borrow cannot be returned as an own handle
    let mut all = imp_workspaces();
    all.retain(|(k, _)| k != "make");
    all.push(workspace("make", &[], vec![ret("r", param("p", "a"))]));
    let e = compile_project(&imp_project(all, IMP_WIT)).unwrap_err();
    assert!(e.block_id.is_some(), "{e}");
}

// ---- exported resources ----

const EXP_WIT: &str = "package cm:exp;
interface x {
  record state { count: s32, label: string }
  resource counter {
    constructor(start: s32);
    add: func(n: s32) -> s32;
    get: func() -> s32;
    label: func() -> string;
    zero: static func() -> counter;
    merge: func(other: borrow<counter>);
  }
  resource ticker {
    constructor();
    tick: func() -> s32;
  }
  take: func(c: counter) -> s32;
}
world demo { export x; }";

const X: &str = "cm:exp/x";
const COUNTER: &str = "cm:exp/x#counter";
const TICKER: &str = "cm:exp/x#ticker";
const STATE: &str = "cm:exp/x#state";

fn xf(func: &str) -> String {
    format!("{X}#{func}")
}

fn st(count: Value, label: Value) -> Value {
    record("rec", STATE, vec![count, label])
}

fn count_of(id: &str, h: Value) -> Value {
    field(
        id,
        STATE,
        "count",
        rb(
            "cm_resource_state",
            &format!("{id}s"),
            COUNTER,
            vec![("HANDLE", h)],
        ),
    )
}

fn label_of(id: &str, h: Value) -> Value {
    field(
        id,
        STATE,
        "label",
        rb(
            "cm_resource_state",
            &format!("{id}s"),
            COUNTER,
            vec![("HANDLE", h)],
        ),
    )
}

fn exp_workspaces() -> Ws {
    let new_counter = |v: Value| rb("cm_resource_new", "new", COUNTER, vec![("STATE", v)]);
    let set = |id: &str, h: Value, v: Value| {
        rb(
            "cm_resource_set_state",
            id,
            COUNTER,
            vec![("HANDLE", h), ("VALUE", v)],
        )
    };
    vec![
        workspace(
            &xf("[constructor]counter"),
            &[],
            vec![ret(
                "r",
                new_counter(st(param("p", "start"), text("t", "c"))),
            )],
        ),
        workspace(
            &xf("[method]counter.add"),
            &[],
            vec![
                set(
                    "set",
                    param("s1", "self"),
                    st(
                        arith(
                            "a",
                            "ADD",
                            count_of("c1", param("s2", "self")),
                            param("n", "n"),
                        ),
                        label_of("l1", param("s3", "self")),
                    ),
                ),
                ret("r", count_of("c2", param("s4", "self"))),
            ],
        ),
        workspace(
            &xf("[method]counter.get"),
            &[],
            vec![ret("r", count_of("c", param("s", "self")))],
        ),
        workspace(
            &xf("[method]counter.label"),
            &[],
            vec![ret("r", label_of("l", param("s", "self")))],
        ),
        workspace(
            &xf("[static]counter.zero"),
            &[],
            vec![ret("r", new_counter(st(num("z", 0), text("t", "zero"))))],
        ),
        workspace(
            &xf("[method]counter.merge"),
            &[],
            vec![set(
                "set",
                param("s1", "self"),
                st(
                    arith(
                        "a",
                        "ADD",
                        count_of("c1", param("s2", "self")),
                        count_of("c2", param("o", "other")),
                    ),
                    label_of("l1", param("s3", "self")),
                ),
            )],
        ),
        // scalar state (s32)
        workspace(
            &xf("[constructor]ticker"),
            &[],
            vec![ret(
                "r",
                rb(
                    "cm_resource_new",
                    "new",
                    TICKER,
                    vec![("STATE", num("z", 0))],
                ),
            )],
        ),
        workspace(
            &xf("[method]ticker.tick"),
            &[],
            vec![
                rb(
                    "cm_resource_set_state",
                    "set",
                    TICKER,
                    vec![
                        ("HANDLE", param("s1", "self")),
                        (
                            "VALUE",
                            arith(
                                "a",
                                "ADD",
                                rb(
                                    "cm_resource_state",
                                    "g1",
                                    TICKER,
                                    vec![("HANDLE", param("s2", "self"))],
                                ),
                                num("one", 1),
                            ),
                        ),
                    ],
                ),
                ret(
                    "r",
                    rb(
                        "cm_resource_state",
                        "g2",
                        TICKER,
                        vec![("HANDLE", param("s3", "self"))],
                    ),
                ),
            ],
        ),
        // own param of an exported resource (via resource-rep), then drop
        workspace(
            &xf("take"),
            &[("t", "t", "s32")],
            vec![
                setv("s", "t", count_of("c", param("p", "c"))),
                drop_("d", COUNTER, param("p2", "c")),
                ret("r", getv("g", "t")),
            ],
        ),
    ]
}

fn exp_project(workspaces: Ws) -> Project {
    let mut p = project(&[("exp.wit", EXP_WIT)], "cm:exp/demo", workspaces);
    p.resource_state.insert(COUNTER.into(), STATE.into());
    p.resource_state.insert(TICKER.into(), "s32".into());
    p
}

fn exp_bytes() -> Vec<u8> {
    compile_project(&exp_project(exp_workspaces())).unwrap_or_else(|e| panic!("{e}"))
}

fn handle(v: &Val) -> Val {
    let Val::Resource(_) = v else {
        panic!("not a handle: {v:?}")
    };
    v.clone()
}

#[test]
fn exported_resource_state_across_methods() {
    let mut rt = instantiate(&exp_bytes(), |_| {});
    let h = handle(&rt.ok(&xf("[constructor]counter"), &[Val::S32(5)]));
    assert!(same(
        &rt.ok(&xf("[method]counter.add"), &[h.clone(), Val::S32(3)]),
        &Val::S32(8)
    ));
    assert!(same(
        &rt.ok(&xf("[method]counter.add"), &[h.clone(), Val::S32(2)]),
        &Val::S32(10)
    ));
    assert!(same(
        &rt.ok(&xf("[method]counter.get"), std::slice::from_ref(&h)),
        &Val::S32(10)
    ));
    // the label survived the record replacement
    assert!(same(
        &rt.ok(&xf("[method]counter.label"), std::slice::from_ref(&h)),
        &s("c")
    ));
    // a second handle has its own state
    let h2 = handle(&rt.ok(&xf("[constructor]counter"), &[Val::S32(100)]));
    assert!(same(
        &rt.ok(&xf("[method]counter.get"), std::slice::from_ref(&h2)),
        &Val::S32(100)
    ));
    assert!(same(
        &rt.ok(&xf("[method]counter.get"), std::slice::from_ref(&h)),
        &Val::S32(10)
    ));
    // borrow<counter> of another handle
    assert!(
        rt.call(&xf("[method]counter.merge"), &[h.clone(), h2.clone()])
            .unwrap()
            .is_none()
    );
    assert!(same(
        &rt.ok(&xf("[method]counter.get"), std::slice::from_ref(&h)),
        &Val::S32(110)
    ));
    // and onto itself
    assert!(
        rt.call(&xf("[method]counter.merge"), &[h.clone(), h.clone()])
            .unwrap()
            .is_none()
    );
    assert!(same(
        &rt.ok(&xf("[method]counter.get"), &[h]),
        &Val::S32(220)
    ));
}

#[test]
fn exported_resource_static_scalar_state_and_own_param() {
    let mut rt = instantiate(&exp_bytes(), |_| {});
    // static returning an own handle
    let z = handle(&rt.ok(&xf("[static]counter.zero"), &[]));
    assert!(same(
        &rt.ok(&xf("[method]counter.get"), std::slice::from_ref(&z)),
        &Val::S32(0)
    ));
    assert!(same(
        &rt.ok(&xf("[method]counter.label"), std::slice::from_ref(&z)),
        &s("zero")
    ));
    // scalar state is boxed
    let t = handle(&rt.ok(&xf("[constructor]ticker"), &[]));
    for i in 1..=3 {
        assert!(same(
            &rt.ok(&xf("[method]ticker.tick"), std::slice::from_ref(&t)),
            &Val::S32(i)
        ));
    }
    // an export taking own<counter>
    let h = handle(&rt.ok(&xf("[constructor]counter"), &[Val::S32(41)]));
    assert!(same(
        &rt.ok(&xf("take"), std::slice::from_ref(&h)),
        &Val::S32(41)
    ));
    // it was consumed: using it again traps
    assert!(rt.call(&xf("[method]counter.get"), &[h]).is_err());
}

#[test]
fn dropping_an_exported_handle_runs_the_destructor() {
    let mut rt = instantiate(&exp_bytes(), |_| {});
    let h = rt.ok(&xf("[constructor]counter"), &[Val::S32(1)]);
    let Val::Resource(any) = h else { panic!() };
    any.resource_drop(&mut rt.store).unwrap();
}

#[test]
fn analysis_of_exported_resources() {
    let a = analyze(&exp_project(exp_workspaces())).unwrap();
    let j = serde_json::to_value(&a).unwrap();
    let t = &j["types"][COUNTER];
    assert_eq!(t["kind"], "resource");
    assert_eq!(t["exported"], true);
    assert_eq!(t["state"], STATE);
    assert_eq!(t["constructor"], xf("[constructor]counter"));
    assert_eq!(t["statics"], json!([xf("[static]counter.zero")]));
    assert_eq!(t["methods"].as_array().unwrap().len(), 4);
    assert_eq!(j["types"][TICKER]["state"], "s32");
    // functions appear as exports, with the self parameter
    let m = j["exports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == xf("[method]counter.merge"))
        .unwrap();
    assert_eq!(m["kind"], "method");
    assert_eq!(m["resource"], COUNTER);
    assert_eq!(m["params"][0]["type"], format!("borrow<{COUNTER}>"));
    assert_eq!(m["params"][1]["type"], format!("borrow<{COUNTER}>"));
    // toolbox: state blocks next to the drop block, no calls to our own exports
    let cats = j["toolbox"]["contents"].as_array().unwrap();
    let cat = cats.iter().find(|c| c["name"] == X).unwrap();
    let blocks = cat["contents"].as_array().unwrap();
    for ty in [
        "cm_resource_new",
        "cm_resource_state",
        "cm_resource_set_state",
        "cm_resource_drop",
    ] {
        assert!(
            blocks
                .iter()
                .any(|b| b["type"] == ty && b["extraState"]["type"] == COUNTER),
            "{ty}"
        );
    }
    assert!(!blocks.iter().any(|b| b["type"] == "cm_call"));
    // without a configured state type the state is null
    let mut p = exp_project(exp_workspaces());
    p.resource_state.remove(COUNTER);
    let j = serde_json::to_value(analyze(&p).unwrap()).unwrap();
    assert!(j["types"][COUNTER]["state"].is_null());
    assert_eq!(j["types"][TICKER]["state"], "s32");
}

#[test]
fn resource_state_round_trips_in_the_project_file() {
    let p = exp_project(exp_workspaces());
    let text = serde_json::to_string(&p).unwrap();
    assert!(text.contains("\"resource_state\""));
    let back: Project = serde_json::from_str(&text).unwrap();
    assert_eq!(back.resource_state, p.resource_state);
    let none: Project = serde_json::from_str("{}").unwrap();
    assert!(none.resource_state.is_empty());
    assert!(
        !serde_json::to_string(&none)
            .unwrap()
            .contains("resource_state")
    );
}

#[test]
fn missing_or_bad_state_configuration() {
    let mut p = exp_project(exp_workspaces());
    p.resource_state.remove(COUNTER);
    let e = err_of(&p);
    assert!(e.block_id.is_none(), "{e}");
    assert!(
        e.message.contains(COUNTER) && e.message.contains("state type"),
        "{e}"
    );
    let mut p = exp_project(exp_workspaces());
    p.resource_state
        .insert(COUNTER.into(), "no-such-type".into());
    let e = err_of(&p);
    assert!(
        e.block_id.is_none() && e.message.contains("no-such-type"),
        "{e}"
    );
    let mut p = exp_project(exp_workspaces());
    p.resource_state
        .insert(COUNTER.into(), format!("borrow<{COUNTER}>"));
    assert!(err_of(&p).block_id.is_none());
}

#[test]
fn state_type_mismatch_carries_block_id() {
    let mut all = exp_workspaces();
    all.retain(|(k, _)| k != &xf("[constructor]counter"));
    // the state is a record, but a string is given
    all.push(workspace(
        &xf("[constructor]counter"),
        &[],
        vec![ret(
            "r",
            rb(
                "cm_resource_new",
                "new",
                COUNTER,
                vec![("STATE", text("bad", "x"))],
            ),
        )],
    ));
    let e = err_of(&exp_project(all));
    assert_eq!(e.block_id.as_deref(), Some("bad"), "{e}");
    assert!(e.message.contains("mismatch"), "{e}");
    // set_state with the wrong type
    let mut all = exp_workspaces();
    all.retain(|(k, _)| k != &xf("[method]ticker.tick"));
    all.push(workspace(
        &xf("[method]ticker.tick"),
        &[],
        vec![
            rb(
                "cm_resource_set_state",
                "set",
                TICKER,
                vec![("HANDLE", param("h", "self")), ("VALUE", text("bad2", "x"))],
            ),
            ret("r", num("z", 0)),
        ],
    ));
    let e = err_of(&exp_project(all));
    assert_eq!(e.block_id.as_deref(), Some("bad2"), "{e}");
    // a handle of another resource
    let mut all = exp_workspaces();
    all.retain(|(k, _)| k != &xf("[method]ticker.tick"));
    all.push(workspace(
        &xf("[method]ticker.tick"),
        &[],
        vec![ret(
            "r",
            rb(
                "cm_resource_state",
                "st",
                COUNTER,
                vec![("HANDLE", param("h", "self"))],
            ),
        )],
    ));
    let e = err_of(&exp_project(all));
    assert_eq!(e.block_id.as_deref(), Some("h"), "{e}");
}

// ---- composition ----

const LIB_WIT: &str = "package dep:acc;
interface res {
  resource accumulator {
    constructor(start: s32);
    add: func(n: s32) -> s32;
    total: func() -> s32;
    zero: static func() -> accumulator;
  }
  sink: func(a: accumulator);
}
world acc-impl { export res; }";

/// A library component exporting `dep:acc/res`, written with blocks (scalar state).
fn acc_lib() -> Vec<u8> {
    let r = "dep:acc/res#";
    let state = |id: &str, h: Value| rb("cm_resource_state", id, ACC, vec![("HANDLE", h)]);
    let ws = vec![
        workspace(
            &format!("{r}[constructor]accumulator"),
            &[],
            vec![ret(
                "r",
                rb(
                    "cm_resource_new",
                    "n",
                    ACC,
                    vec![("STATE", param("p", "start"))],
                ),
            )],
        ),
        workspace(
            &format!("{r}[method]accumulator.add"),
            &[],
            vec![
                rb(
                    "cm_resource_set_state",
                    "set",
                    ACC,
                    vec![
                        ("HANDLE", param("s1", "self")),
                        (
                            "VALUE",
                            arith(
                                "a",
                                "ADD",
                                state("g1", param("s2", "self")),
                                param("n", "n"),
                            ),
                        ),
                    ],
                ),
                ret("r", state("g2", param("s3", "self"))),
            ],
        ),
        workspace(
            &format!("{r}[method]accumulator.total"),
            &[],
            vec![ret("r", state("g", param("s", "self")))],
        ),
        workspace(
            &format!("{r}[static]accumulator.zero"),
            &[],
            vec![ret(
                "r",
                rb("cm_resource_new", "n", ACC, vec![("STATE", num("z", 0))]),
            )],
        ),
        workspace(
            &format!("{r}sink"),
            &[],
            vec![drop_("d", ACC, param("p", "a"))],
        ),
    ];
    let mut p = project(&[("lib.wit", LIB_WIT)], "dep:acc/acc-impl", ws);
    p.resource_state.insert(ACC.into(), "s32".into());
    compile_project(&p).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn compose_with_a_bound_library_exporting_a_resource() {
    let lib = acc_lib();
    let mut p = project(&[("demo.wit", IMP_WIT)], "cm:imp/demo", imp_workspaces());
    p.sources.push(Source::wasm("lib.wasm", &lib));
    p.bindings.insert("dep:acc/res".into(), "lib.wasm".into());
    assert_eq!(analyze(&p).unwrap().bindable["dep:acc/res"], ["lib.wasm"]);
    let bytes = compose_project(&p).unwrap_or_else(|e| panic!("{e}"));
    // no host implementation at all: the library provides the resource
    let mut rt = instantiate(&bytes, |_| {});
    assert!(same(&rt.ok("run", &[Val::S32(10)]), &Val::S32(22)));
    assert!(same(&rt.ok("run-static", &[]), &Val::S32(1)));
    let h = rt.ok("make", &[Val::S32(40)]);
    assert!(same(
        &rt.ok("peek", std::slice::from_ref(&h)),
        &Val::S32(40)
    ));
    assert!(same(&rt.ok("eat", &[h]), &Val::S32(40)));
}

// ---- cells ----

fn cm_cell(vars: &[(&str, &str, &str)], body: Vec<Value>, value: Option<Value>) -> Value {
    let mut ins = Vec::new();
    if !body.is_empty() {
        ins.push(("BODY", chain(body)));
    }
    if let Some(v) = value {
        ins.push(("VALUE", v));
    }
    let b = bk("cm_cell", "hat", Value::Null, ins, Value::Null);
    let variables: Vec<Value> = vars
        .iter()
        .map(|(id, name, ty)| json!({ "id": id, "name": name, "type": ty }))
        .collect();
    json!({ "blocks": { "blocks": [b] }, "variables": variables })
}

fn code(id: &str, name: &str, ws: Value) -> Cell {
    Cell::Code {
        id: id.into(),
        name: name.into(),
        workspace: ws,
        output: None,
    }
}

fn notebook(cells: Vec<Cell>) -> Project {
    let mut p = project(&[("exp.wit", EXP_WIT)], "cm:exp/demo", vec![]);
    p.notebook = Notebook { cells };
    p
}

struct Counter;

thread_local! {
    static COUNTS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

fn new_count(v: i32) -> u32 {
    COUNTS.with(|c| {
        c.borrow_mut().push(v);
        c.borrow().len() as u32 - 1
    })
}

/// The designed component, played by host closures: `cm:exp/x` with a host `counter`.
fn host_counter(linker: &mut Linker<Log>) {
    let mut i = linker.instance(X).unwrap();
    i.resource("counter", ResourceType::host::<Counter>(), |_, _| Ok(()))
        .unwrap();
    i.func_wrap("[constructor]counter", |_, (n,): (i32,)| {
        Ok((Resource::<Counter>::new_own(new_count(n)),))
    })
    .unwrap();
    i.func_wrap("[method]counter.get", |_, (c,): (Resource<Counter>,)| {
        Ok((COUNTS.with(|v| v.borrow()[c.rep() as usize]),))
    })
    .unwrap();
    i.func_wrap(
        "[method]counter.add",
        |_, (c, n): (Resource<Counter>, i32)| {
            Ok((COUNTS.with(|v| {
                let mut v = v.borrow_mut();
                v[c.rep() as usize] += n;
                v[c.rep() as usize]
            }),))
        },
    )
    .unwrap();
    i.resource("ticker", ResourceType::host::<Counter>(), |_, _| Ok(()))
        .unwrap();
}

fn run_cell(p: &Project, id: &str) -> (Rt, Option<Val>) {
    let bytes = compile_cell(p, id).unwrap_or_else(|e| panic!("{e}"));
    let engine = wasmtime::Engine::default();
    let component = wasmtime::component::Component::new(&engine, &bytes).unwrap();
    let mut linker = Linker::new(&engine);
    host_counter(&mut linker);
    let root = &mut linker.root();
    root.func_wrap("assert-failed", |_, (_m,): (String,)| Ok(()))
        .unwrap();
    root.func_wrap("cell-a", |_, ()| {
        Ok((Resource::<Counter>::new_own(new_count(77)),))
    })
    .unwrap();
    linker.define_unknown_imports_as_traps(&component).unwrap();
    let mut store = wasmtime::Store::new(&engine, Log::new());
    let instance = linker.instantiate(&mut store, &component).unwrap();
    let mut rt = Rt { store, instance };
    let r = rt.call("run", &[]).unwrap_or_else(|e| panic!("{e:?}"));
    (rt, r)
}

fn xcall(id: &str, func: &str, args: Vec<Value>) -> Value {
    call(id, Some(X), func, args)
}

#[test]
fn cells_call_exported_resources_and_return_handles() {
    let a = cm_cell(
        &[("c", "c", COUNTER), ("n", "n", "s32")],
        vec![
            setv(
                "s1",
                "c",
                xcall("k", "[constructor]counter", vec![num("three", 3)]),
            ),
            setv(
                "s2",
                "n",
                xcall(
                    "a",
                    "[method]counter.add",
                    vec![getv("g1", "c"), num("four", 4)],
                ),
            ),
            bk(
                "cm_assert",
                "as",
                json!({ "MSG": "sum" }),
                vec![("COND", cmp("eq", "EQ", getv("g2", "n"), num("seven", 7)))],
                Value::Null,
            ),
            // `get` takes the handle as a borrow
        ],
        Some(getv("g3", "c")),
    );
    let b = cm_cell(
        &[("c", "c", COUNTER)],
        vec![setv(
            "s1",
            "c",
            bk(
                "cm_cell_ref",
                "ref",
                Value::Null,
                vec![],
                json!({ "cell": "a" }),
            ),
        )],
        Some(xcall("g", "[method]counter.get", vec![getv("g1", "c")])),
    );
    let p = notebook(vec![code("c1", "a", a), code("c2", "b", b)]);
    let an = analyze_cell(&p, "c1").unwrap();
    assert_eq!(an.result_type, COUNTER);
    assert!(an.wit.contains("counter"), "{}", an.wit);
    let an2 = analyze_cell(&p, "c2").unwrap();
    assert_eq!(an2.result_type, "s32");
    assert_eq!(an2.refs, ["a"]);
    // the cell toolbox: calls under Component, drop but no state blocks under the interface
    let cats = an.toolbox["contents"].as_array().unwrap();
    let comp = cats.iter().find(|c| c["name"] == "Component").unwrap();
    assert!(
        comp["contents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["extraState"]["func"] == "[method]counter.add")
    );
    let blocks = cats.iter().find(|c| c["name"] == X).unwrap()["contents"]
        .as_array()
        .unwrap();
    assert!(blocks.iter().any(|b| b["type"] == "cm_resource_drop"));
    assert!(!blocks.iter().any(|b| b["type"] == "cm_resource_new"));

    let (_, r) = run_cell(&p, "c1");
    assert!(matches!(r, Some(Val::Resource(_))), "{r:?}");
    let (_, r) = run_cell(&p, "c2");
    assert!(same(&r.unwrap(), &Val::S32(77)));
}

#[test]
fn cells_may_not_use_the_state_blocks() {
    for blk in [
        rb(
            "cm_resource_new",
            "bad",
            COUNTER,
            vec![("STATE", num("n", 1))],
        ),
        rb(
            "cm_resource_state",
            "bad",
            COUNTER,
            vec![("HANDLE", xcall("k", "[static]counter.zero", vec![]))],
        ),
    ] {
        let ws = cm_cell(&[], vec![], Some(blk));
        let p = notebook(vec![code("c1", "a", ws)]);
        let e = analyze_cell(&p, "c1").unwrap_err();
        assert_eq!(e.block_id.as_deref(), Some("bad"), "{e}");
        assert!(e.message.contains("cell"), "{e}");
    }
}

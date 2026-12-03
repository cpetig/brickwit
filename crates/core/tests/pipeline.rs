//! End-to-end tests: Blockly JSON fixtures -> component -> run with wasmtime.

use brickwit_core::{CompileError, compile};
use wasmtime::component::{
    Component, ComponentNamedList, Instance, Lift, Linker, Lower, TypedFunc,
};
use wasmtime::{Engine, Store};

const CALC_WIT: &str = "package cm:demo;\nworld demo { export calc: func(a: s32, b: s32) -> s32; }";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn build(wit: &str, world: &str, fixtures: &[&str]) -> Result<Vec<u8>, CompileError> {
    let sources: Vec<String> = fixtures.iter().map(|f| fixture(f)).collect();
    let refs: Vec<&str> = sources.iter().map(String::as_str).collect();
    compile(wit, world, &refs)
}

struct Running {
    store: Store<()>,
    instance: Instance,
}

fn instantiate(bytes: &[u8]) -> Running {
    let engine = Engine::default();
    let component = Component::new(&engine, bytes).expect("generated component is valid");
    let mut store = Store::new(&engine, ());
    let instance = Linker::new(&engine)
        .instantiate(&mut store, &component)
        .expect("instantiates");
    Running { store, instance }
}

impl Running {
    fn call<P, R>(&mut self, name: &str, params: P) -> R
    where
        P: ComponentNamedList + Lower + Send + Sync + 'static,
        R: ComponentNamedList + Lift + Send + Sync + 'static,
    {
        let f: TypedFunc<P, R> = self
            .instance
            .get_typed_func(&mut self.store, name)
            .expect(name);
        f.call(&mut self.store, params).expect("call succeeds")
    }
}

fn run_calc(fixture_name: &str) -> Running {
    instantiate(&build(CALC_WIT, "demo", &[fixture_name]).expect("compiles"))
}

#[test]
fn calc_abs_diff() {
    let mut r = run_calc("calc_absdiff");
    assert_eq!(r.call::<_, (i32,)>("calc", (10, 3)), (7,));
    assert_eq!(r.call::<_, (i32,)>("calc", (3, 10)), (7,));
    assert_eq!(r.call::<_, (i32,)>("calc", (-4, -4)), (0,));
}

#[test]
fn while_loop_sum() {
    let wit = "package cm:demo;\nworld w { export sum: func(n: s32) -> s32; }";
    let mut r = instantiate(&build(wit, "w", &["while_sum"]).unwrap());
    assert_eq!(r.call::<_, (i32,)>("sum", (10,)), (55,));
    assert_eq!(r.call::<_, (i32,)>("sum", (0,)), (0,));
}

#[test]
fn until_loop() {
    let wit = "package cm:demo;\nworld w { export count: func(n: s32) -> s32; }";
    let mut r = instantiate(&build(wit, "w", &["until_count"]).unwrap());
    assert_eq!(r.call::<_, (i32,)>("count", (10,)), (12,));
}

#[test]
fn else_if_chain() {
    let wit = "package cm:demo;\nworld w { export classify: func(x: s32) -> s32; }";
    let mut r = instantiate(&build(wit, "w", &["else_if"]).unwrap());
    assert_eq!(r.call::<_, (i32,)>("classify", (-5,)), (10,));
    assert_eq!(r.call::<_, (i32,)>("classify", (0,)), (20,));
    assert_eq!(r.call::<_, (i32,)>("classify", (7,)), (30,));
}

#[test]
fn bool_logic_short_circuits() {
    // Both functions divide by `b`, which would trap if the right side ran for b == 0.
    let wit = "package cm:demo;\nworld w {
        export safe-and: func(a: s32, b: s32) -> bool;
        export safe-or: func(a: s32, b: s32) -> bool;
    }";
    let mut r = instantiate(&build(wit, "w", &["logic_and", "logic_or"]).unwrap());
    assert_eq!(r.call::<_, (bool,)>("safe-and", (10, 0)), (false,));
    assert_eq!(r.call::<_, (bool,)>("safe-and", (10, 2)), (true,));
    assert_eq!(r.call::<_, (bool,)>("safe-and", (10, 10)), (false,));
    assert_eq!(r.call::<_, (bool,)>("safe-or", (10, 0)), (true,));
    assert_eq!(r.call::<_, (bool,)>("safe-or", (10, 2)), (true,));
    assert_eq!(r.call::<_, (bool,)>("safe-or", (10, 10)), (false,));
}

#[test]
fn f64_arithmetic_with_other_signature() {
    let wit = "package cm:demo;\nworld w { export mean-square: func(x: f64, y: f64) -> f64; }";
    let mut r = instantiate(&build(wit, "w", &["f64_hyp"]).unwrap());
    // The literal `2` is inferred as f64.
    assert_eq!(r.call::<_, (f64,)>("mean-square", (3.0, 4.0)), (12.5,));
}

#[test]
fn division_by_zero_traps() {
    let wit = "package cm:demo;\nworld w { export safe-and: func(a: s32, b: s32) -> bool; }";
    let mut r = instantiate(&build(wit, "w", &["logic_and"]).unwrap());
    let f: TypedFunc<(i32, i32), (bool,)> =
        r.instance.get_typed_func(&mut r.store, "safe-and").unwrap();
    // b != 0 holds, so the division runs; i32::MIN / -1 overflows and traps.
    assert!(f.call(&mut r.store, (i32::MIN, -1)).is_err());
}

fn expect_error(fixture_name: &str, block_id: Option<&str>) -> CompileError {
    let err = build(CALC_WIT, "demo", &[fixture_name]).expect_err("must fail");
    assert_eq!(err.block_id.as_deref(), block_id, "{err}");
    err
}

#[test]
fn error_type_mismatch() {
    let e = expect_error("err_type_mismatch", Some("cmp"));
    assert!(e.message.contains("expected s32, found bool"), "{e}");
}

#[test]
fn error_operand_type_mismatch() {
    expect_error("err_operand_mismatch", Some("add"));
}

#[test]
fn error_missing_input() {
    let e = expect_error("err_missing_input", Some("add"));
    assert!(e.message.contains("missing input B"), "{e}");
}

#[test]
fn error_missing_return() {
    expect_error("err_missing_return", Some("fn"));
}

#[test]
fn error_unknown_export_and_missing_workspace() {
    let wit = "package cm:demo;\nworld w { export other: func(a: s32, b: s32) -> s32; }";
    let e = build(wit, "w", &["calc_absdiff"]).unwrap_err();
    assert_eq!(e.block_id.as_deref(), Some("fn"));
    let e = build(CALC_WIT, "demo", &[]).unwrap_err();
    assert!(e.message.contains("no workspace implements"), "{e}");
}

#[test]
fn error_bad_wit_and_json() {
    assert!(
        compile("not wit", "demo", &[])
            .unwrap_err()
            .block_id
            .is_none()
    );
    assert!(
        compile(CALC_WIT, "demo", &["{"])
            .unwrap_err()
            .message
            .contains("invalid workspace JSON")
    );
}

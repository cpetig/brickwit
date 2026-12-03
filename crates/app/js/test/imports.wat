(module
  (import "dep:math/ops@1.2.0" "square" (func $square (param i32) (result i32)))
  (import "dep:math/ops@1.2.0" "log" (func $log (param i32)))
  (import "dep:math/ops@1.2.0" "big-add" (func $bigadd (param i64 i64) (result i64)))
  (import "$root" "world-ping" (func $ping (param i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "calc") (param i32 i32) (result i32)
    local.get 0 call $square call $log
    local.get 1 call $ping drop
    local.get 0 local.get 1 i32.add)
  (func (export "dep:math/stats@1.2.0#mean-of") (param f64 f64) (result f64)
    local.get 0 local.get 1 f64.add f64.const 2 f64.div)
  (func (export "big") (param i64 i64) (result i64) local.get 0 local.get 1 call $bigadd)
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0))

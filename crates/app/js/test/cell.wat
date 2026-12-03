(module
  (import "dep:math/stats@1.2.0" "mean-of" (func $mean (param f64 f64) (result f64)))
  (import "$root" "calc" (func $calc (param i32 i32) (result i32)))
  (import "$root" "cell-prev" (func $prev (result i32)))
  (import "$root" "assert-failed" (func $af (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 8) "prev must be 7")
  (func (export "run") (result i32)
    (local $v i32)
    call $prev
    i32.const 7
    i32.ne
    if i32.const 8 i32.const 14 call $af end
    call $prev i32.const 5 call $calc local.set $v
    local.get $v
    f64.const 1 f64.const 3 call $mean i32.trunc_f64_s
    i32.add)
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0))

(module
  (memory (export "memory") 1)
  (func (export "dep:math/ops#square") (param i32) (result i32) local.get 0 local.get 0 i32.mul)
  (func (export "dep:math/ops#log") (param i32))
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0))

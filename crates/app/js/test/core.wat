(module
  (memory (export "memory") 1)
  (func (export "calc") (param i32 i32) (result i32) local.get 0 local.get 1 i32.sub)
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0))

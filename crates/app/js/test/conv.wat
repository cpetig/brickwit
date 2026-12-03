(module
  (import "$root" "src-p" (func $src_p (param i32)))
  (import "$root" "src-s" (func $src_s (param i32)))
  (import "$root" "src-r" (func $src_r (param i32 i32)))
  (import "$root" "src-o" (func $src_o (param i32)))
  (import "$root" "src-oo" (func $src_oo (param i32)))
  (import "$root" "src-v" (func $src_v (param i32)))
  (import "$root" "src-c" (func $src_c (result i32)))
  (import "$root" "src-f" (func $src_f (result i32)))
  (import "$root" "src-l" (func $src_l (param i32)))
  (import "$root" "src-lp" (func $src_lp (param i32)))
  (import "$root" "src-t" (func $src_t (param i32)))
  (import "$root" "src-ch" (func $src_ch (result i32)))
  (import "$root" "src-u" (func $src_u (param i32) (result i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 4096))
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $p i32)
    global.get $heap local.get 2 i32.add i32.const 1 i32.sub
    i32.const 0 local.get 2 i32.sub i32.and local.set $p
    local.get $p local.get 3 i32.add global.set $heap
    local.get $p)
  ;; pass-through of import results (retptr 16 -> same ptr returned)
  (func (export "get-p") (result i32) i32.const 16 call $src_p i32.const 16)
  (func (export "get-s") (result i32) i32.const 16 call $src_s i32.const 16)
  (func (export "get-r") (param i32) (result i32) local.get 0 i32.const 16 call $src_r i32.const 16)
  (func (export "get-o") (result i32) i32.const 16 call $src_o i32.const 16)
  (func (export "get-oo") (result i32) i32.const 16 call $src_oo i32.const 16)
  (func (export "get-v") (result i32) i32.const 16 call $src_v i32.const 16)
  (func (export "get-c") (result i32) call $src_c)
  (func (export "get-f") (result i32) call $src_f)
  (func (export "get-l") (result i32) i32.const 16 call $src_l i32.const 16)
  (func (export "get-lp") (result i32) i32.const 16 call $src_lp i32.const 16)
  (func (export "get-t") (result i32) i32.const 16 call $src_t i32.const 16)
  (func (export "get-ch") (result i32) call $src_ch)
  (func (export "get-u") (param i32) (result i32) local.get 0 call $src_u)
  ;; echo: store flat params to the return area at 64
  (func (export "echo-p") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-s") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-l") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-lp") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-r") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store8 i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-o") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store8 i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-v") (param i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store8 i32.const 68 local.get 1 i32.store i32.const 64)
  (func (export "echo-oo") (param i32 i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store8 i32.const 68 local.get 1 i32.store8 i32.const 72 local.get 2 i32.store i32.const 64)
  (func (export "echo-t") (param i32 i32 i32) (result i32)
    i32.const 64 local.get 0 i32.store i32.const 68 local.get 1 i32.store i32.const 72 local.get 2 i32.store i32.const 64)
  (func (export "echo-c") (param i32) (result i32) local.get 0)
  (func (export "echo-f") (param i32) (result i32) local.get 0)
  (func (export "echo-ch") (param i32) (result i32) local.get 0)
  (func (export "echo-u") (param i32) (result i32) local.get 0)
  ;; div(a,b) -> result<u32,string>: ok at disc 0 payload u32; err disc 1 string "div0" at data 8
  (data (i32.const 8) "div0")
  (func (export "div") (param i32 i32) (result i32)
    local.get 1 i32.eqz
    if
      i32.const 64 i32.const 1 i32.store8
      i32.const 68 i32.const 8 i32.store
      i32.const 72 i32.const 4 i32.store
    else
      i32.const 64 i32.const 0 i32.store8
      i32.const 68 local.get 0 local.get 1 i32.div_u i32.store
    end
    i32.const 64))

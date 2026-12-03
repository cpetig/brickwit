# M5 – Resources: contract between `core` and `app`

Builds on M1–M4 (m1..m4-spec.md); their contracts hold unless changed here.

## Goal

WIT resources work in both directions.

- **Imported resources** come from dependencies. The designed component calls
  their constructors, methods and static functions, passes handles around,
  and drops owned handles.
- **Exported resources** are implemented by the designed component. Each
  exported resource has a **state type** chosen by the user, which can be any
  supported type key, typically a record. Constructors, methods and static
  functions are export workspaces like any other. Blocks create handles from
  a state, read a handle's state, and replace it.

Still unsupported after M5: async, `future`, `stream`, `error-context`.

## Type keys

| WIT | type key |
|---|---|
| `own<foo>` / bare `foo` in a signature | `dep:x/y#foo` (the resource's named key) |
| `borrow<foo>` | `borrow<dep:x/y#foo>` |

`Analysis.types` gains

```jsonc
"dep:x/y#counter": {
  "kind": "resource", "name": "counter", "docs": "",
  "exported": false,                      // true if the designed world exports the interface defining it
  "constructor": "dep:x/y#[constructor]counter" | null,   // FuncInfo keys
  "methods": ["dep:x/y#[method]counter.add", ...],
  "statics": ["dep:x/y#[static]counter.zero", ...],
  "state": "cm:demo/x#counter-state" | null   // exported only: the configured state type, or null if not set yet
}
```

Resource functions appear in `Analysis.imports` / `exports` as ordinary
`FuncInfo`s. Their `func` is the WIT function name (`[constructor]counter`,
`[method]counter.add`, `[static]counter.zero`), `key` is `<iface>#<func>`,
methods list `self: borrow<…>` as the first param, and a constructor's result
is the own type. `FuncInfo` gains `"resource": "<resource key>" | null` and
`"kind": "freestanding" | "constructor" | "method" | "static"`.

## Project

```jsonc
"resource_state": { "cm:demo/x#counter": "cm:demo/x#counter-state" }   // exported resource key -> state type key
```

An exported resource without a configured state type makes `compile_project`
fail with a clear message, and no block id.

## Semantics

- **Handles and ownership.** An own handle may be used where a borrow is
  expected: an implicit borrow, lowered as the same handle. Passing an own
  handle to a function that takes `own<T>` moves it. brickwit does **not**
  check linearity statically. Misuse, such as using a moved handle, traps at
  run time in the host, as the canonical ABI requires.
- **Borrowed parameters.** Borrow handles of *imported* resources that an
  export receives as parameters are dropped by generated code before the
  export returns. The canonical ABI traps otherwise. Verify this against
  wit-component/wasmtime behaviour and against what wit-bindgen generates.
- **Owned handles.** Own handles that are never dropped are leaked, which is
  acceptable, as memory is too.
- **Exported resource representation.** `rep` is the address of an 8-byte
  cell in linear memory holding the address of the current state value.
  Replacing state writes a new address into the cell, so values stay
  immutable. The destructor (`[dtor]`) is a no-op export.

## Blocks

| type | extraState | inputs | result |
|---|---|---|---|
| `cm_call` (existing) | `{iface, func}` with func = `[constructor]…` / `[method]…` / `[static]…` | method: `ARG0` = self | per FuncInfo |
| `cm_resource_drop` | `{type: resource key}` | `VALUE` (own handle) | statement |
| `cm_resource_new` | `{type}` (exported resource) | `STATE` (state type) | own handle |
| `cm_resource_state` | `{type}` (exported resource) | `HANDLE` (own or borrow) | state type |
| `cm_resource_set_state` | `{type}` (exported resource) | `HANDLE`, `VALUE` (state type) | statement |

Exported constructor, method and static workspaces are export workspaces as in
M2. In a method, `cm_param` `self` is the `borrow<…>` handle. A constructor
returns an own handle, typically built with `return cm_resource_new(state)`.
Inside the designed component, a borrow of an exported resource is its `rep`.
For an own handle of an exported resource, generated code uses
`[resource-rep]`.

Core module naming (verify with wit-component):

- Imported resources: module `<iface>`, fields `[constructor]foo`,
  `[method]foo.bar`, `[static]foo.baz`, `[resource-drop]foo`.
- Exported resources: module `[export]<iface>`, fields `[resource-new]foo`,
  `[resource-rep]foo`, `[resource-drop]foo`. Exports are
  `<iface>#[constructor]foo`, `<iface>#[method]foo.bar`,
  `<iface>#[static]foo.baz` and `<iface>#[dtor]foo`.

Toolbox: in each interface category, each resource gets its constructor,
method and static `cm_call` blocks and `cm_resource_drop`. Exported resources
also get `cm_resource_new`, `cm_resource_state` and `cm_resource_set_state`.

## Composition and notebook

- **`compose_project`** binds interfaces containing resources like any other
  interface.
- **Cells** can call constructors, methods and statics of resources exported by
  the designed world. Cells cannot use `cm_resource_new`, `cm_resource_state`
  or `cm_resource_set_state`, because the cell does not implement the
  resource.
- **Cell references:** a cell whose result is a resource handle can be
  referenced by later cells within the same session. Its stored output
  cannot be restored after a reload, so it is marked
  "resource: run again".

## App (M5)

- **jco conventions to verify:** a resource is a JS class. The constructor is
  `new Foo(...)`, methods are camelCase instance methods, statics are static
  methods, and drop is `[Symbol.dispose]()` or jco's equivalent.
- **Stubs for unbound imported resources:** generated JS classes whose
  constructors, methods and statics log the call and return default values. A
  stub instance carries a number shown in the call log, for example
  `counter#1.add(5)`.
- **State type picker:** each exported resource has one in the Design view,
  stored in `resource_state`. It uses `variable_types` plus "new record…",
  which is not required: picking an existing type is enough.
- **Run panel:** parameters of a resource type cannot be entered. Such exports
  are run from the notebook, and the Run panel says so. Resource results are
  shown as `<counter #n>`.
- **Notebook:**
  - Pass resource objects from the designed instance into cell instances.
    Verify that jco accepts an exported resource object of instance A as the
    imported resource of instance B for the same interface. If it does not,
    find a workaround and document it.
  - Visualize a resource result as a badge `resource counter #n`.
- **Demo:** a `dep:math` imported resource, for example `accumulator` with
  `add` and `total`, used by `calc`. An exported `counter` resource with a
  record state type. A notebook cell that creates a counter, calls methods and
  asserts on the total.

## Tests

- **Core (wasmtime):**
  - imported resources, using host-defined resources in the Linker:
    constructor, method, static, drop, borrow passing, own passing (move), and
    a borrowed param of an export being dropped before return;
  - exported resources: constructor, state read and replace across several
    method calls on the same handle, a static returning an own handle, a
    method taking `borrow<T>` of another instance, and an export taking
    `own<T>` (via resource-rep);
  - composition with a bound library exporting a resource;
  - cells calling exported resource methods;
  - errors with block ids: state type mismatch, state blocks on imported
    resources, a missing state type configuration.
- **App:**
  - node tests: stub resource classes, and passing a resource object between
    two jco instances;
  - headless smoke test: the demo, including the counter notebook cell.

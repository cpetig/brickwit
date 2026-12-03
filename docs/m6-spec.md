# M6 – Component-model async (WASI p3): contract between `core` and `app`

Builds on M1–M5 (m1..m5-spec.md). Their contracts hold unless this spec changes them.

## Goal

Design components that use the component-model async ABI: `async func`,
`stream<T>`, `future<T>`, and handles nested in other types. Fixed-length lists
`list<T, N>` come along too, because the motivating example uses them.

**Motivating example.** A user-supplied AUTOSAR-style pair of components (see
the interfaces below). The acceptance goal is to rebuild a component with the
`position-server3` world from blocks and compose it with the user's
`com3.wasm`, which imports `autosar:classic/swc-position-server`. The binaries
are third-party: they stay **out of the repo**. Use them only in local checks
from the scratchpad (path below). Repo tests use our own similar WIT
(`brickwit:test/...`).

```wit
// position-server3 (world): import aptiv:wasm-helpers/{intervals, dlt};
//                            export run: async func(); export autosar:classic/swc-position-server;
interface intervals { create-interval: async func(ns: u64) -> stream; }
interface dlt {
  enum log-level { off, fatal, error, warn, info, debug, verbose }
  record log-info { session-id: u16, level: log-level }
  send-log-message: func(info: log-info, payload: list<u8>) -> result;
}
interface swc-position-server {
  record position { x: s32, y: s32, z: s32 }
  record sum-product { sum: s32, product: s32 }
  resource instance {
    constructor();
    get-result: async func() -> stream<sum-product>;
    set-position: func(position: option<stream<position>>);
  }
}
// com3 additionally exports autosar:classic/can with record can-frame { id: u32, dlc: u8, data: list<u8, 8> }
// and resource instance { constructor(); set-rx: func(frames: stream<can-frame>);
//                         get-tx: async func() -> stream<can-frame>; statistics: func() -> com-stats; }
```

Local copies, untrusted, read-only:
`/tmp/claude-1000/-home-christof-src-cm-blockly/a7a0a331-92d2-46bd-b4e6-8dcb4eb2cd1e/scratchpad/poscom/{com3,position-server3}.wasm`.
The user's reference composition is
`wasm-tools compose com3.wasm -o composed.wasm -d position-server3.wasm`.

## Type keys

| WIT | key | notes |
|---|---|---|
| `stream<T>` / `stream` | `stream<T>` / `stream` | readable end; a handle; own semantics (moved when passed) |
| `future<T>` / `future` | `future<T>` / `future` | readable end |
| writable ends | `stream-writer<T>`, `stream-writer`, `future-writer<T>`, `future-writer` | internal only (variables, blocks); never in WIT signatures |
| `list<T, N>` | `list<T, N>` | fixed length; flattens like a tuple of N |

Handles (resources, streams and futures) may now be nested in `option`,
`result`, `record`, `variant`, `tuple` and lists, including resource state
types. `borrow<…>` stays top-level-only, as in WIT. `FuncInfo` gains
`"async": bool`, and async functions are supported, including async resource
methods.

## Execution model

- **Async exports** are lifted **async without a callback**, so they are
  stackful. The body is straight-line code that may block.
  - `cm_return` calls `task.return` and then exits.
  - The new `cm_task_return` calls `task.return` and **continues running**.
    This is how a function returns a stream and keeps producing items.
  - `task.return` twice traps. Falling off the end without either is a
    compile error, unless the function has no result. In that case it
    returns implicitly at the end.
- **Sync exports** cannot block. Stream and future reads, writes and selects
  in a sync function are compile errors. Creating, dropping or storing
  handles is allowed, as `set-position` needs.
- **Calls to async imports** use the async lower and wait for the subtask to
  finish via a waitable set. To the user they behave like ordinary blocking
  calls. They are allowed only in async functions.
- **Stream and future operations** use the async variants and block through
  `waitable-set.wait` when an operation returns BLOCKED.
- Use the canonical-built-in import names that wit-component expects, and
  verify them by encoding and running in wasmtime with the
  `component-model-async` feature. Take wit-bindgen's generated names and
  wit-component's tests as the reference.

## Blocks

| type | extraState | inputs / fields | result |
|---|---|---|---|
| `cm_task_return` | – | `VALUE` iff result | statement; continue after returning |
| `cm_discard` | – | `VALUE` (any) | statement; evaluates and discards (general fix: value-returning calls as statements) |
| `controls_flow_statements` (Blockly std) | – | field `FLOW` ∈ BREAK CONTINUE | statement; innermost loop (`while`, `for each`, `stream for each`, `select`) |
| `cm_stream_new` | `{type: "stream<T>"}` | fields `READ`, `WRITE` (typed variables `stream<T>`, `stream-writer<T>`) | statement |
| `cm_stream_write` | – | `STREAM` (writer), `VALUE` (T; none for unit streams) | `bool`: false if the reader was dropped |
| `cm_stream_read` | – | `STREAM` (reader) | `option<T>` (`option<tuple<>>` → for unit streams result is `bool`); none / false = ended |
| `cm_stream_for_each` | – | field `VAR` (T; absent for unit streams), `STREAM`, statement `DO` | statement; until the stream ends |
| `cm_future_new` | `{type: "future<T>"}` | fields `READ`, `WRITE` | statement |
| `cm_future_write` | – | `FUTURE` (writer), `VALUE` | statement |
| `cm_future_read` | – | `FUTURE` (reader) | `option<T>`; none if the writer was dropped |
| `cm_close` | – | `HANDLE` (stream/future reader or writer) | statement; drops the end |
| `cm_select` | `{branches: [{var: varId \| null}]}` | `STREAM0..` (readers), statements `DO0..` | statement; loops waiting for an item from any listed stream, binds it to that branch's variable and runs the branch; an ended stream leaves the set; ends when all have ended or on `break` |

Typing for the new blocks:

- **Stream and future types:** `cm_stream_new` / `cm_future_new` take their
  element type from `extraState.type`; the variables must match.
- **Lists:** `list<T, N>` values are built with `cm_list_create`
  (`itemCount == N` required) and read with `cm_list_get` and
  `cm_list_length`.
- **Toolbox:** a new "Async" category holds all blocks above (generic, with
  type pickers). Interface categories list async functions like other
  functions.

## Composition

`wac-graph` 0.12 is built on the older wasm-tools 0.258 family and may not
handle async types. Check this first. If it fails, or to drop the duplicate
wasm-tools family, switch composition to the `wasm-compose` crate (0.263
family, the engine behind `wasm-tools compose`). Keep `compose_project`'s
contract and the M5 resource type-import workaround, or show it is no longer
needed. The composition of a blocks-built position server with `com3.wasm`
must validate.

## Browser execution (app)

First, find out whether the bundled jco (`@bytecodealliance/jco`, upgrade if
needed) can transpile and run components that use the component-model async
ABI: async lifts and lowers, streams and futures, and the `waitable-set`
built-ins. A JSPI-based mode may need a flag. Check what headless Chrome
supports. Record the findings in `crates/app/README.md`.

- **If it works:** the Run panel and notebook run async exports.
  - Results that are streams are shown as live lists that fill as items
    arrive, with a Stop button.
  - Stream parameters accept a JSON array that the app writes into a fresh
    stream.
  - Stub imports returning `stream` produce N items: the default value, or
    ticks for unit streams. N is configurable per stub, and items come every
    100 ms.
- **If it does not:** async exports are shown with a clear "runs outside the
  browser only (wasmtime)" note. Build, analysis and download still work.
  Notebook cells that call async exports report the same note.

Either way, the app needs:

- blocks for everything above, with type pickers, the `cm_select` mutator
  (add/remove branches) and an "Async" toolbox category;
- the `async` badge on tabs;
- the demo extended with a small async interface: an exported
  `ticker: async func(n: u32) -> stream<u32>` built from blocks with
  `cm_task_return` and a loop, plus a consumer cell or export.

## Tests

**Core (wasmtime, `component-model-async`)**

- async export returning a value; async import call;
- `cm_task_return` followed by streaming N items, consumed by the host;
- stream read, for-each and select over two streams, break and continue;
- futures;
- handles inside option, record and resource state, i.e. `set-position`
  storing `option<stream<position>>` in the state that `get-result` reads;
- `list<T, N>` round-trip;
- sync-context errors with block ids.

**Composition**

- A blocks-built provider of an interval-like stream interface, composed with
  a blocks-built consumer and run.
- A **local-only check, not a committed test:** a blocks-built
  `position-server3` replacement, from a fixture project whose WIT is
  extracted from `position-server3.wasm` at test time, composed with the
  scratchpad `com3.wasm`. It validates, and `run` executes with a host
  `intervals` and `dlt`. Report the result.

Prefer guest components built by brickwit over host-side stream
implementations where that keeps tests simpler.

**App**

- node tests for whichever execution path applies;
- smoke tests for the async demo.

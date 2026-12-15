# GUI API prototype: close and resize flows

**Prototype only. Not product code. Not meant to be merged.**

Evaluates the close and resize flows of `docs/PROPOSAL-GUI-API.md`
(PR 247) in code: a fake in-memory compositor and client model
`CloseRequested` + `answer_close(Close/KeepOpen/Pending)` (incl. the
GUI-047 second-close rule and GUI-044 force-close confirmation),
`Configure` with an explicit `configure_serial` ack on `Submit`
(incl. zero-damage state-only acks), and title sanitization (GUI-046).

There is no kernel and no real IPC. The crate depends on
`gui/proto` (`toren-gui-proto`) only to reuse its `Rejection`
vocabulary.

Run the tests from this directory:

```sh
cargo test
```

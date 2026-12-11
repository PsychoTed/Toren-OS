# GUI toolkit prototype validation

John ran the SDL2 desktop demo on December 11, 2026 on commit
`37057e3bde46abe3f5392532f993e9b9b68cb1a4`. Both runs used Linux Mint
and the Swedish UI. The demo was started with:

```sh
cargo run --locked --manifest-path gui/linux/Cargo.toml -- --sv
```

| Host | Observed result |
| --- | --- |
| AMD E2-9000e Radeon R2 | Tab and Enter, pointer and left click, minimize and close with the window's X button passed. The terminal printed both `Cancel` and `Accept`. |
| Intel Core i5-3230M | The window opened, the terminal printed both actions repeatedly, and the demo exited back to the shell. |

The same revision also passed the headless suite, the shared lifecycle scenario
through SDL offscreen and Clippy for the SDL crate in the development workspace.
The lifecycle scenario exercises buffer pressure, an unsignalled acquire point,
early release, discarded frames, hiding and recovery with late events. The SDL
test reads pixels back before presenting and recreates the renderer on simulated
peer loss.

The desktop runs cover the SDL host demo. Toren IPC and a Toren-native
compositor were outside these runs.

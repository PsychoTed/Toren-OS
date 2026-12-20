### Apps: fat LTO for release builds

- The `apps/` workspace builds release binaries with fat LTO and one codegen unit, so the unused parts of the statically linked toolkit, Cosmic Text and tiny-skia are dropped. Debug builds, `cargo test` and the way an app is written are unchanged.

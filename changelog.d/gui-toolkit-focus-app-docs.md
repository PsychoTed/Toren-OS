### App toolkit: focus hand-back, app docs and template (GUI-084, GUI-089, GUI-093)

- `Task::Focus(id)` moves keyboard focus to the element with that `.id(..)` and `Task::Unfocus` clears it, so a game can take Enter and Space back after a click on a toolbar button. `Ui::focused` shows where focus is; `App::key` documents where a key goes.
- `make app-docs` builds the app API's rustdoc (`toren-gui`'s toolkit and `toren-app` for the Toren target); CI builds it with warnings as errors.
- `toren-app`'s crate documentation is a file-by-file template for a new app (Cargo.toml, build.rs with the generated message IDs, main.rs with `libtoren::entry!` and `toren_app::run`); `apps/README.md` lists every place an app must be registered today.
- `toren-app`'s heap maps itself on the first allocation, so an app's initial state may allocate before `run`.

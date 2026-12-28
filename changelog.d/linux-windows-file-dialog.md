### Linux: Windows programs open Toren's file dialog

- A Windows program that asks which file to open or where to save gets Toren's own dialog, with the user's real folders, and then
  that one file. Before, it only saw its own `C:`. It goes for both ways that Windows has for this, in 32-bit and 64-bit programs. Controls that a program adds to
  Windows' dialog are not in it.
- The build needs two more Rust targets, `x86_64-pc-windows-msvc` and `i686-pc-windows-msvc`, but neither Microsoft's linker nor
  its libraries. `rustup` fetches them by itself (`rust-toolchain.toml`).
- The dialog of installed apps begins in the user's Documents, and names a Windows program without an installer as its file.

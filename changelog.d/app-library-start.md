### App library

- `apps run <app>` starts an app from Flathub that is installed (ADR-0065, step 4). It sees its own files and its runtime, both only to read, and has a folder of its own for its data, which stays when the app is removed. It gets the internet only if it says that it wants it.
- Linux programs: what a program sees as `/` can be made of several folders, each with a capability of its own. A rename or a hard link between them gets `EXDEV`.
- `tfs-server`: `TREE_TO_READ` opens a folder for a client that can change nothing in it. 24 folders can be open at once instead of 8, because an app has four.

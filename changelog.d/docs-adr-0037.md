### Docs: ADR-0037 powerbox file open and save (Decided)

- How toolkit apps open and save the user's files without ambient file access: a trusted
  `powerbox` dialog process, a compositor-checked request on user input, a badged
  tfs-server capability for the chosen file or folder only, session-long grants with opt-in
  persistence ("Always allow in this folder"), a per-app Permissions page instead of extra
  prompts, `files` / `files-rw` manifest grants, the toolkit API, and the kernel,
  tfs-server and GUI protocol changes it needs. Nothing is implemented yet; kernel badges come first.

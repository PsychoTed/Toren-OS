### Docs: ADR-0037 powerbox file open and save (Proposal)

- How toolkit apps open and save the user's files without ambient file access: a trusted
  `powerbox` dialog process, a compositor-checked request on user input, a badged
  tfs-server capability for the chosen file or folder only, session-long grants with opt-in
  persistence, `files` / `files-rw` manifest grants, the toolkit API, and the kernel,
  tfs-server and GUI protocol changes it needs. Nothing is implemented yet.

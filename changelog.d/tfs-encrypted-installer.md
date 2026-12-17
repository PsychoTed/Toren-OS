### TFS encryption, step 3: the installer encrypts every install

- `installer` is encrypted-only: after the typed code and before anything is written it shows a
  24-word recovery key (four numbered columns), has four words at random positions typed back
  (a wrong one shows the key again), suggests a five-word password and asks for the password
  twice; fewer than 12 characters needs a typed `weak`. Ctrl+C writes nothing. It then formats
  encrypted TFS and opens it again with the recovery key and with the password. Keys and the
  suggestion come only from the hardware random generator; without one it stops before writing.
  The questions are in `user/installer/src/ask.rs`, their rules in `secrets.rs` (host tests).
- ABI 0.31: launcher op 8 (`install`) takes the caller's `console` handle as its argument; the
  kernel lends that console to the installer and puts the caller's binding back when it ends.
  The user shell passes its console. The installer gets `argon2-kib` and the same raised page
  limit as `tfs-server`, so its password slot costs up to 1 GiB of Argon2id.
- Tests: `install-virtio` and `install-ahci` answer the questions from the installer's output
  (`install-ahci` with a wrong word and two different passwords first); each boot from the
  installed disk unlocks it with the chosen password, and the Toren partition must not hold the
  test file's text in plain.

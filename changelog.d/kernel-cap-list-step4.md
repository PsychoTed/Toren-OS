### `cap list` (0.5 step 4)
- New shell command `cap list [pid]` (and `--json`): per process the capability budget used, and per handle the object kind and number, rights, flags, derivation depth and origin. A revoked handle is listed as revoked until it is closed; a slot reserved for a transfer in progress is not listed.
- Each capability records its origin: the process that created or derived it (0 = the kernel), kept when it is transferred. Object numbers are per-kind counters (notifications got one), never kernel addresses, so the list does not reveal the KASLR layout.
- `Table::list` allocates its result before taking the table and arena locks (no allocation under them).
- Self-test `cap_list` (60 self-tests): exact list after create, derive, transfer (origin kept), revoke and close, and with a reservation in progress. Mutation-checked (origin not recorded; reserved slot listed). `test=json` also runs `cap list --json`.
- Size: release kernel text 148 → 155 KiB (the two shell functions, `Table::list`, strings); image 272 → 288 KiB because the text crossed a page boundary in each rounded segment. Still under the soft limit (300).

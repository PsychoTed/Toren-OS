### Kernel: endpoint badges (ABI 0.39, ADR-0037)

- `cap_badge` (46) mints a send-only child of an unbadged endpoint capability with `RECEIVE`,
  carrying a nonzero 64-bit badge; derived and transferred copies keep it, the holder cannot
  read it, and revoking the server's capability reaches it. `ipc_badge` (47) gives the receiver
  the badge of an open call's capability (0 = unbadged). First step of the powerbox: tfs-server
  will mint one badge per granted file or folder instead of one endpoint per grant.
- libtoren: `Endpoint::mint` and `ReplyToken::badge`.
- New self-test `ipc_badge` (78 self-tests). Release kernel unchanged at 528 KiB (page-rounded,
  same as main before this change).

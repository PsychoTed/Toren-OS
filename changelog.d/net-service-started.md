### The network service runs in Toren

- The kernel starts `net-service` at boot and restarts it up to three times if it crashes. It has no network code of
  its own (`kernel/src/net.rs`), only the ends of two endpoints.
- New shell commands: `net` shows the connection, `ping <address or name>` checks that a machine answers. Only
  the shell gets the network capability. Not on the install boot.
- **There is no network driver yet**, so `net` says so on every machine.

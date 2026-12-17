### Kernel: start the settings service (ADR-0028)
- When the ISO has a `settings-server` module, the kernel starts it on first use with RECEIVE on a
  `settings` endpoint and SEND on the file service's settings endpoint as `files` (settings
  directories only). The managed desktop's compositor and the terminal get SEND on `settings`, also
  after a compositor restart. Without the module nothing starts and clients get no `settings`
  capability, so they keep their built-in defaults.
- A crashed settings server is started again on the same endpoint, at most three times per boot, so
  clients keep their capability. Power-off and restart stop the settings service before the file
  service, so a save in progress completes.
- Release kernel +4 KiB (548 → 552 KiB on main with TFS-026; soft limit 512, hard 640): the settings start, restart and stop
  code, the file service's second endpoint and its test steps. No size-for-safety trade-off was made.

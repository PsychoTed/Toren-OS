### Docs: how Chromium's processes will be locked in (ADR-0063, proposal)

- Design for confining the processes that show web pages: Chromium's own Linux calls take away their capabilities, and
  the services refuse them everything that they do not hold already. Nothing is built yet: Chromium still runs with `--no-sandbox`.
- `SECURITY_MODEL.md` says that all programs of one `linux` command have the same rights.

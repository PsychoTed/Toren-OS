### Ask whether there is a newer Toren (ADR-0058, step 4)
- `update check` asks GitHub, only when it is typed, whether there is a newer version. The question is the same from every computer and does not say which version it has. An answer counts only if a notice key signed it and the main key signed the version that it names. There is no notice key yet, so it says that it cannot check.
- `tools/sign-update` makes the notice key, and signs and checks notices. That key can never sign an update.
- Programs can follow a web page that has moved, to places that they allow (`toren-web`).

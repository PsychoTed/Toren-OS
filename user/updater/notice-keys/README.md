# Keys for notices

`update-check` believes a notice that says which version is the latest (ADR-0058, section 8) if it is signed with the key of any `*.pub`
file here. There is none yet, so it says that it cannot check.

The files are made by `tools/sign-update new-notice-key`. The private half is a secret on GitHub. It is weaker than the keys in
[`../keys`](../keys/README.md): it can never sign an update.

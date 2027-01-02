# Keys for notices

`update-check` believes a notice that says which version is the latest (ADR-0058, section 8) if it is signed with the key of any `*.pub`
file here.

| File | Fingerprint | Since |
| --- | --- | --- |
| `notice.pub` | `a3f8104d7410ca34` | 2027-01-02 |

The fingerprint is what `tools/sign-update` shows for the key: the first 8 bytes of the SHA-384 of the file after its first 16 bytes.

The files are made by `tools/sign-update new-notice-key`. The private half is a secret on GitHub. It is weaker than the keys in
[`../keys`](../keys/README.md): it can never sign an update.

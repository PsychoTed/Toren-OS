# Keys for update files

`updater` trusts an update file (docs/INSTALLER.md, "Update files") that is signed with the key of
any `*.pub` file here, and no other.

| File | Fingerprint | Since |
| --- | --- | --- |
| `toren.pub` | `5976cde6bd25c48e` | 2026-12-30 |

The fingerprint is what `tools/sign-update` shows for the key: the first 8 bytes of the SHA-384 of the file after its first 16 bytes.

The files are made by `tools/sign-update new-key`. Only the public half belongs here: the private
key stays on a USB stick that is never in a computer with a network.

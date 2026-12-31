### Signed update files for a running Toren (ADR-0058, step 3)
- In an ordinary boot from a disk, `update` installs the file `toren.update` from a USB stick while Toren runs. The new version goes into the system slot that is not running, is offered in the start menu for a try, and becomes the usual one when it has worked for a minute. Files are not touched.
- The file must have two right signatures, SLH-DSA-SHA2-256s and ML-DSA-87, and may not be older than the running version. The person approves each update with a code.
- `updater` can reach only the other slot, and the partition server enforces it. While the running version is itself on trial, nothing is written.
- `tools/sign-update` makes the key, signs and checks the files, on a computer without a network. `make update-file` makes the file to sign.
- ABI 0.68: launcher operation 11.
- The release kernel is over the soft size limit, at 704 KiB (hard limit 768 KiB).
- `updater` trusts John's public key, fingerprint `5976cde6bd25c48e`. The first Toren with it is installed from a stick; after that, update files work. An update can bring another key.

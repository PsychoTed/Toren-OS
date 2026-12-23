# ADR-0048: Toren remembers Wi-Fi networks on the encrypted disk, and never shows a password

- **Status:** Proposal. Decided by John on 2026-12-22: the networks are kept on the encrypted disk where users and programs do not find them, and a password is never shown
- **Type:** Architecture, security
- **Supplements:** [ADR-0022](0022-driver-strategy.md), [ADR-0028](0028-settings-storage-and-themes.md), [ADR-0038](0038-filesystem-layout-and-volume-names.md)
- **Date:** 2026-12-23

## Context

`wifi <network>` asks for the password after every start, because nothing keeps it. A remembered password has to be readable by a program without the user typing anything, so it cannot be protected as well as the user's own login password, of which only a hash is stored. What we can choose is who reads it and where it lies.

Today the password goes from the shell to `vm-host` and from there to Linux in the driver VM. `net-service` never sees it.

## Decision

1. **Where.** In a file in a protected directory of its own, `/system/secrets`. Ordinary file calls, folder grants, tree calls (Linux programs), the powerbox and the settings service never reach it, and a list of `/system` does not show it. It is protected in the same way as the settings directories (ADR-0028): `tfs-server` decides by the endpoint a call arrives on.
2. **Who.** Only `vm-host` gets a sender on that endpoint, `tfs-secrets`. It already handles the password, so no new program sees one.
3. **Never shown.** `vm-host` answers with names only. There is no call that returns a password, so neither the shell nor Settings can show one, whatever a user asks for. If that is ever added, it is for an administrator only and needs its own decision.
4. **Only on an encrypted disk.** `tfs-server` refuses to write below `/system/secrets` when the pool is not encrypted, or is in RAM. The rule is in the server and not in its client, so a mistake in `vm-host` cannot put a password on an open disk. `wifi` then says that the network is not remembered, and why.
5. **No second encryption with a key that lies beside it.** It would look safe without being safe. The disk's encryption (TFS) protects the file when the machine is off.
6. **Only what worked, and only when asked.** After a login that succeeded, the shell asks if the network is to be remembered. A login that failed is never kept.
7. **Networks without a password are not remembered.** Toren would otherwise join anybody's access point that uses the same name.
8. **At start,** once the disk is unlocked, `vm-host` joins the network that was used last. If that is not in reach it tries the next one. A network that the user names, or `wifi --leave`, goes before this. Linux gets one network's password at a time, the one it is to join, never the list.
9. **A network's name is sent out only if it is hidden.** Today the guest asks for the network by name (`scan_ssid=1`), which tells everybody nearby what it is called. With remembered networks a laptop would do that everywhere. The user is to say when a network is hidden; all others are only listened for. This needs a new guest, so it comes in a step of its own: `tools/driver-vm/guest.txt` names that guest. Until images have it, the name is sent out.
10. **When volumes come** (ADR-0038), `/system` is read-only and settings move to `/config`, which gets a snapshot at every save. A forgotten password would stay in those. Secrets therefore get a volume of their own, `secrets`: encrypted, without snapshots, written by the services that own a directory in it.

## What this does not protect against

- Somebody who can read the memory of the running machine.
- `vm-host` itself being taken over: it can read every remembered network. Linux in the driver VM can only give away the one it joined.
- Copies of old blocks on the disk after a network is forgotten, until TFS reuses them. They are encrypted like everything else there.

Storing the WPA2 key instead of the password would hide a password that is used elsewhere too. WPA3 needs the password itself, so both kinds would have to be stored. Not done.

## Consequences

- One more endpoint in `tfs-server`, one more grant in the kernel (`fs.rs`, `virtual_guest/host.rs`), no new system call.
- At most 16 networks. The Wi-Fi protocol gets `JOIN_KNOWN`, `REMEMBER`, `LIST` and `FORGET`; the shell gets `wifi --list` and `wifi --forget <network>`. Settings can use the same calls later.
- Toren started from a USB stick forgets everything at power off, as before. Only an installed Toren remembers.

## Tests

The file cannot be opened through `tfs`, a tree call, the powerbox or the settings endpoint. An unencrypted pool refuses the write. A wrong password and a network without one are not kept. Forgetting removes it. After a restart from an encrypted disk image in QEMU, the network is joined without a question. The password is in neither the log nor Linux's console.

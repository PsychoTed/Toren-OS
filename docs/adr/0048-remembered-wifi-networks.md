# ADR-0048: Toren remembers Wi-Fi networks on its disk, and never shows a password

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one). Decided by John on 2026-12-22: the networks are kept on the encrypted disk where users and programs do not find them, and a password is never shown. **Changed by John on 2026-12-29:** the disk no longer has to be encrypted; without encryption the networks are in an encrypted file (points 4 and 5)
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
4. **On any disk, but never as text.**
   - On an encrypted disk TFS protects the file when the machine is off, and nothing is added.
   - On a disk that is not encrypted, also a USB stick that Toren is installed on, `tfs-server` encrypts what it writes below `/system/secrets` with AES-256-GCM-SIV, the cipher of TFS's own blocks. The key is 32 random bytes that this Toren makes the first time, and every write has a new random nonce. This is done in the server and not in its client, so a mistake in `vm-host` cannot put a password on the disk as text.
   - A pool in RAM keeps nothing, so `tfs-server` refuses to write there. `wifi` and the desktop's panel then say that the network is not remembered, and why.
5. **The key lies on the same disk, and we say so.** It is in `/config/keys/secrets`, a directory that no client reaches. Whoever takes the disk and knows where to look can read the passwords. What the encryption gives is that a password does not stand on the disk as text, for whoever searches it or gets a copy of a part of it. Before the user answers if the network is to be remembered (in the panel: beside the box, while it is chosen), the shell and the panel say in one line that whoever takes the disk can read the password. Later the computer's TPM can hold the key, and then a disk that is taken alone is not enough. Only the place of the key changes then. Not built.
6. **Only what worked, and only when asked.** After a login that succeeded, the shell asks if the network is to be remembered. The panel has a box beside the password instead, chosen from the start: a login can take long, and whoever clicked elsewhere meanwhile missed the question (John, 2026-12-31). The password goes to the disk only after that login has succeeded. A login that failed is never kept.
7. **Networks without a password are not remembered.** Toren would otherwise join anybody's access point that uses the same name.
8. **At start,** once the disk is unlocked, `vm-host` joins the network that was used last. If that is not in reach it tries the next one. A network that the user names, or `wifi --leave`, goes before this. Linux gets one network's password at a time, the one it is to join, never the list.
9. **A network's name is sent out only if it is hidden.** Asking for a network by name (`scan_ssid=1`) tells everybody nearby what it is called, and a laptop with remembered networks would do that everywhere. The user says when a network is hidden (`wifi --hidden`), and that is remembered with it; all others are only listened for.
10. **When volumes come** (ADR-0038), `/system` is read-only and settings move to `/config`, which gets a snapshot at every save. A forgotten password would stay in those. Secrets therefore get a volume of their own, `secrets`: encrypted, without snapshots, written by the services that own a directory in it. In a pool that is not encrypted, point 4 goes on inside it, and the key gets a place without snapshots too.

## What this does not protect against

- Somebody who can read the memory of the running machine.
- `vm-host` itself being taken over: it can read every remembered network. Linux in the driver VM can only give away the one it joined.
- Somebody who takes a disk that is not encrypted (point 5), or starts another system on that computer.
- Copies of old blocks on the disk after a network is forgotten, until TFS reuses them. They are encrypted like the file was.

Storing the WPA2 key instead of the password would hide a password that is used elsewhere too. WPA3 needs the password itself, so both kinds would have to be stored. Not done.

## Consequences

- One more endpoint in `tfs-server`, one more grant in the kernel (`fs.rs`, `virtual_guest/host.rs`), no new system call.
- At most 16 networks. The Wi-Fi protocol gets `JOIN_KNOWN`, `REMEMBER`, `LIST` and `FORGET`; the shell gets `wifi --list` and `wifi --forget <network>`. Settings can use the same calls later.
- Toren started from the installation image keeps its files in RAM and forgets everything at power off, as before. Only an installed Toren remembers, on whichever disk.
- If the key or the file is damaged, the networks are gone: the log says so, and the next one that is remembered begins a new file.

## Tests

The file cannot be opened through `tfs`, a tree call, the powerbox or the settings endpoint. A pool in RAM refuses the write. On a disk that is not encrypted the password is not in the clear, every write differs, no endpoint reaches the key, and a damaged file or key counts as none. A wrong password and a network without one are not kept. Forgetting removes it. After a restart in QEMU, from an encrypted disk image and from one that is not, the network is joined without a question. The password is in neither the log nor Linux's console.

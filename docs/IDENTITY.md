# Identity and ownership

Status: design. How permissions are granted is stated in [CAPABILITIES.md](CAPABILITIES.md). Decision:
[ADR-0014](adr/0014-ownership.md).

## Three levels instead of root

| Level | What | How |
|---|---|---|
| **User** | Regular user and daily work | Own master key, own volumes, programs receive only the capabilities the user grants them |
| **Administrator** | Temporary, specific administrative actions (install programs, add users, change network) | Granted as time-limited capabilities for a specific action, after confirmation via the **trusted path** |
| **System Owner** | Owns the system's root of trust and security policy: signing keys, update sources, own system builds, whether verified boot is on | Not an account you log in as. An owner identity confirmed via secure system dialog or recovery mode |

**Ownership and execution permissions are two different things.** That the owner is logged in gives no programs the owner's power.
A regular program can never receive System Owner capabilities, only *request* an action that the owner
confirms via the trusted path.

Principle 5 requires that the owner truly owns: they can change keys, install their own build and disable
verification (see [BOOT.md](BOOT.md)). Otherwise we have only replaced root with another authority, e.g.
the project itself.

## Trusted path

A key combination that only the system can intercept (like Ctrl+Alt+Del in Windows NT). Password and
confirmation dialogs for Administrator and System Owner are shown only there, so that a program cannot display
a fake dialog.

## Identities

| Object | Identity | Comment |
|---|---|---|
| Installation | Locally generated random identity | **Never sent automatically to external services.** Must not become a tracking tool |
| User | Internal, permanent ID (random) | The username is only a label and can be changed without rebuilding permissions |
| Program | Package identity + verified publisher (the publisher's public key) | Permissions carry over across updates from the same publisher. Another publisher with the same program name inherits nothing |
| Process | Temporary process ID | Not reused during a run |
| Volume | Permanent volume UUID | Included in the encryption's AAD (see TFS.md) |
| System service | Defined service identity, part of the signed system volume | |
| Device | Hardware identity + local assignment | Hardware IDs (serial numbers) are not shown to programs without capability |
| Capability | Unforgeable handle in the kernel | See CAPABILITIES.md |

## Open questions

- How does one prove one is System Owner on a machine without TPM (Pi 5)? Proposal: owner password +
  recovery key as fallback.
- Multiple owners (family computer)? Proposal: one owner, multiple administrators.
- Should user IDs be globally unique (for moving a home volume between machines)?

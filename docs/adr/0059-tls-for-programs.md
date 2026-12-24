# ADR-0059: TLS for programs

- **Status:** Decided (John, 2026-12-23) for point 2: these libraries for now, and a reviewed one later. The rest is a proposal
- **Type:** Architecture, security, dependencies
- **Supplements:** [ADR-0009](0009-post-quantum-cryptography.md) (algorithms), [ADR-0032](0032-network-stack-and-browser-track.md) (TLS in the program), [ADR-0053](0053-tcp-and-udp-for-programs.md) (TCP)
- **Date:** 2026-12-23

## Context

A program has TCP, but most servers speak only `https`. The first app on the internet, for the weather, needs it too.
ADR-0032 has decided that TLS is a library in the program and that it is rustls. It left open who does the cryptography
for rustls, because the usual choices are partly C and assembly.

Toren's own programs are built for `x86_64-unknown-none`: no standard library, no vector registers for the compiler.
A program may use SSE itself, but not AVX.

| For rustls | Checked how | On Toren today |
|---|---|---|
| aws-lc-rs 1.20, the default | Amazon's library with FIPS validations and proofs for parts | No: needs the standard library ("we currently do not support a `#![no_std]` build") |
| ring 0.17.14 | From BoringSSL, in very wide use | No: refuses to build for a target without SSE2 for the compiler |
| Graviola 0.4.6 | Assembly with proofs for parts, from s2n-bignum | No: needs AVX2 and ADX, which Toren does not give programs and older machines such as an Ivy Bridge laptop do not have |
| rustls-rustcrypto 0.1.0-pre.0 | RustCrypto's algorithms (next table). The connection to rustls says "do not use this in production" | Builds. No post-quantum key exchange |

The first two become possible with a target of our own that has SSE, or with the standard library.

## Decision

1. **A library of our own, `user/toren-tls`,** which a program links. It carries no bytes: the program does that between it
   and its socket, so all of it is tested on the host. `net-service` never sees what is inside.
2. **rustls does the protocol, and RustCrypto, curve25519-dalek and libcrux the algorithms.** We write the part between them ourselves
   (about 570 lines, `provider.rs` and `signatures.rs`) instead of taking rustls-rustcrypto, which is not finished,
   has parts we do not need and lacks the post-quantum exchange. No algorithm is written by us.

   | Part | From | Checked by others |
   |---|---|---|
   | Protocol, certificates | rustls, rustls-webpki | In wide use |
   | AES-GCM | `aes-gcm` | NCC Group 2020, no significant findings |
   | X25519 | `x25519-dalek`, `curve25519-dalek` | In Signal. Much of version 4.1.3 is formally verified, we use 5.1 |
   | ML-KEM-768 | `libcrux-ml-kem`, the portable code | Formally verified by its authors, no independent audit |
   | Signatures with RSA | `rsa` | An audit in 2019. Its known weakness is in the use of private keys, and we have none |
   | Signatures with P-256 and P-384 | `p256`, `p384` | **No independent audit** |

   So nobody from outside has checked the whole. What a mistake could mean: somebody on the way, such as the
   owner of a Wi-Fi network, reads or changes what a program sends and gets. It does not reach other programs, the
   files or the disk encryption. Of the algorithms only P-256 and P-384 have no audit at all, and there we only check signatures, without secrets.
3. **Only TLS 1.3,** with AES-256-GCM first and AES-128-GCM for servers that have nothing else. An older server is refused with
   a message of its own.
4. **Hybrid key exchange first:** X25519MLKEM768, so that what is recorded today stays secret from a later quantum computer unless both
   are broken. [CRYPTO.md](../CRYPTO.md) calls it the floor. For servers of others we accept X25519 alone as well, because
   refusing would only cut programs off from them. The program can ask which one it was (`is_post_quantum`), and an own service of Toren's
   must insist on the hybrid. SecP384r1MLKEM1024, for CNSA 2.0, comes when servers offer it.
5. **Whom we trust:** the authorities of Mozilla's list (`webpki-roots`), as new as Toren itself. A program can add certificates that the
   user trusts. There is no switch for accepting a bad certificate.
6. **Nothing that follows the user:** no session tickets, so a server cannot recognise a program by its last connection.

## To be replaced

The cryptography is swapped for a reviewed library as soon as one can be built for Toren's programs ([#857](https://github.com/PsychoTed/Toren-OS/issues/857)): aws-lc-rs once
they have the standard library, or ring once they have a target with SSE. It is all in this one crate, and programs see only `Connection`, so no
program changes then.

## Not solved

- **Withdrawn certificates** are not noticed before they run out. The browsers' lists for that come with a service of their own later.
- **The clock** decides whether a certificate is valid. If it is wrong, the connection is refused, with a message about the time.
- A list of authorities that is only renewed with Toren gets old on a machine that is not updated.

## Consequences

- The tests have a server with AWS-LC's cryptography, so a mistake that both sides would share is found. They cover false, old and changed
  certificates and any bytes from the network.
- Programs that use TLS grow by about 1.1 MiB, nearly all of it code (`fetch`, x86-64, 2026-12-23). It needs a thread with a bigger stack than the 16 KiB of the first one.

## Sources

[ring's advisory, withdrawn](https://rustsec.org/advisories/RUSTSEC-2025-0007), [rustls-rustcrypto](https://github.com/rustcrypto/rustls-rustcrypto), [post-quantum libraries in Rust, July 2025](https://www.projecteleven.com/blog/the-state-of-post-quantum-cryptography-in-rust-the-belt-is-vacant), and the README files of the versions named here, read on 2026-12-23.

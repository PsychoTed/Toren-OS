# Security

## Status

Toren OS is an experimental hobby project in an early stage (0.x). **It provides no
security guarantees today.** Programs and drivers run in user mode in their own address spaces and
reach devices and services only through capabilities, and a disk can be installed encrypted. But there
is no IOMMU isolation (every machine is in the Basic tier, where DMA-capable drivers are trusted) and no
verified boot, and the protections against leaks in the CPU cover only a part: Intel CPUs open to Meltdown
run programs without the kernel in their page tables, but two threads of the same core are not kept apart
([DOS-267](https://github.com/PsychoTed/Toren-OS/issues/858)). Do not use it for anything that needs to be
protected.

What works, what works partly and what is only planned:
[Protections](docs/SECURITY_MODEL.md#protections-what-exists-today).

Which guarantees the system *shall* provide, and their boundaries, are stated in
[docs/SECURITY\_MODEL.md](docs/SECURITY_MODEL.md). The threat model is stated in
[docs/THREAT\_MODEL.md](docs/THREAT_MODEL.md).

## Versions receiving security fixes

|Version|Support|
|-|-|
|0.x|Latest version only, best effort|

## Reporting a vulnerability

Report vulnerabilities privately through GitHub's private vulnerability reporting:
[Security → Report a vulnerability](https://github.com/PsychoTed/Toren-OS/security/advisories/new).
Please do not open a public issue for a vulnerability.

Please include: which version, how the bug is reproduced (preferably in QEMU), and which invariant in
SECURITY\_MODEL.md is broken.

## What we promise

* To respond and acknowledge as soon as we can (it is a hobby project, so it may take days).
* To fix, document in CHANGELOG.md and credit the reporter (if they wish).
* No security marketing: issues are described as they are.


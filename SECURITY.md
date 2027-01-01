# Security

## Status

Toren OS is an experimental hobby project in an early stage (0.x). **It provides no
security guarantees today.** Programs and drivers run in user mode in their own address spaces and
reach devices and services only through capabilities, and a disk can be installed encrypted. A device
reaches only the memory that its driver was given where the computer has an IOMMU that Toren can use
(Intel VT-d or AMD-Vi). Without one, drivers whose devices read and write memory by themselves are trusted.
There is no verified boot, so someone with the computer in hand can replace the system. The protections against
leaks in the CPU are listed with their limits in SECURITY\_MODEL.md. Do not use it for anything that needs to be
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

* To take every report as soon as we can. Toren is a small project with very few people, so we promise no response time:
  it may take days, and longer when somebody is away. Times will be promised when there are enough people to keep them.
* To say so openly if a fault cannot be fixed soon, so that people can decide for themselves.
* To fix, document in CHANGELOG.md and credit the reporter (if they wish).
* No security marketing: issues are described as they are.


# Security

## Status

Disruption OS is an experimental hobby project in an early stage (0.x). **It provides no
security guarantees today.** Everything runs in ring 0 and there is no isolation between programs. Do not use it
for anything that needs to be protected.

Which guarantees the system *shall* provide, and their boundaries, are stated in
[docs/SECURITY\_MODEL.md](docs/SECURITY_MODEL.md). The threat model is stated in
[docs/THREAT\_MODEL.md](docs/THREAT_MODEL.md).

## Versions receiving security fixes

|Version|Support|
|-|-|
|0.x|Latest version only, best effort|

## Reporting a vulnerability

The project does not have a public repo yet. Once it does, vulnerabilities will be reported privately via
the repo's security reporting feature (e.g. GitHub Security Advisories), not as open issues.
This file will then be updated with the exact path.

Please include: which version, how the bug is reproduced (preferably in QEMU), and which invariant in
SECURITY\_MODEL.md is broken.

## What we promise

* To respond and acknowledge as soon as we can (it is a hobby project, so it may take days).
* To fix, document in CHANGELOG.md and credit the reporter (if they wish).
* No security marketing: issues are described as they are.


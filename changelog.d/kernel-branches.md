### Toren decides which programs are foreign, and protects the kernel from them (DOS-303)

- Every Linux and Windows program is marked as foreign by Toren before it starts, and nothing that it does removes the mark.
- The kernel is protected against Spectre v2 from foreign programs and virtual machines. Where the processor can do it by itself it covers all programs. Older ones pay for it at each system call, so there `branches = "all"`, `"guard"` (the default) or `"off"` in `toren/boot.conf`, or `branches=` on the boot line, chooses.
- `security` shows it. Toren's own programs are covered only with `all` ([ADR-0076](docs/adr/0076-foreign-code-is-marked-by-toren.md)).

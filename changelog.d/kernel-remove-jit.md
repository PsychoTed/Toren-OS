### Kernel memory protection
- DOS-041: Remove unused kernel JIT mappings and classify every writable alias of executable kernel memory as a W^X violation.
- Retire the three allocator-specific self-tests with their removed API. Keep the alias-detection test and verify that runtime kernel mappings reject executable flags.

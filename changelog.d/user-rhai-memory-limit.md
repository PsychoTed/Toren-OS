### Scripts have a memory limit with a clear message

- `rhai` stops a script that uses more than 12 MiB of memory in all and says so. Before, a map that grew through `m[key] = value` was not measured, and the script ended without a message when its 16 MiB were full (DOS-226, #617).

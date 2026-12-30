### The kernel is protected from Spectre v2 on AMD Zen 1 and Zen 2 without IBRS (DOS-315)

- Processors such as the Ryzen 7 3700X lack what the protection used, so there was none. Now the processor forgets all learned branches each time a Linux or Windows program enters the kernel. That also stops Retbleed there. The setting is the same as for other processors.
- `security` no longer names IBRS in that line, since there are now two ways.

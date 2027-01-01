### Divisions no longer leak between programs on AMD's Zen 1 (DOS-361)

- Ryzen 1000 and 2000, the first EPYC, some Ryzen and Athlon 3000 with graphics, and Hygon's processors left parts of a division where another
  program could find them (CVE-2025-54505). Toren now tells each CPU to leave nothing, and `security` shows it. Not tried on such a computer (#1308).

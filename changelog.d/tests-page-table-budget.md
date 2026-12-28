### The budget check of page tables no longer fails by chance (DOS-302)

- The hard limit for the page tables in use after boot is 224 KiB instead of 192. The same build of main measured 188 to 196 KiB, since a few tables depend on random placement. It still catches a leak.

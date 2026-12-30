### A new thread starts at once on a processor core that rests (DOS-319)

- Before, the core noticed the thread at its next timer tick, up to 10 ms later, unless the core that made it got free first. That goes for new programs too.
- New self-test: `spawn_ipi`.

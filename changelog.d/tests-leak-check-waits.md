### Self-tests: the leak check waits for the last programs to be cleaned up (DOS-173)

- It gave them 20 ms. On a slow computer another core could still be freeing one, and it counted as a leak.

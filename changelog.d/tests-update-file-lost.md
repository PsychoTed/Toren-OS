### Tests: tell a lost file from a lost key

- `update-file` checks that every boot uses the pool on the disk, and reads `/a.txt` back right after it was written. A lost key, files in RAM and a lost file now look different (DOS-271).

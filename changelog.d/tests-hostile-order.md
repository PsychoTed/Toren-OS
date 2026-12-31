### Tests: the order of a program's capabilities no longer matters (DOS-331, #1224)

- `linux-filter` and the case for programs that lock themselves in compare a program's capabilities sorted by kind, rights and flags. Their numbers in the table depend on what else the service gives away at that moment.

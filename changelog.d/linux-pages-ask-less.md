### Web pages ask other programs less often

- **Who reads a pipe in small pieces gets up to 32 KiB at once.** Firefox's page gets a film that way, 4 KiB at a time, and asked the service for each piece.
- **A confined process has a pipe to itself in its own memory** (ADR-0069), as all others do. Firefox's page and its extensions wake their own threads through one. They still share memory with no other program.
- Together about a fifth fewer questions while a page loads, and 2 to 4 % more of the computer idle in a 1080p film.

### Web pages ask other programs less often

- **Who reads a pipe in small pieces gets up to 32 KiB at once.** Firefox's page gets a film that way, 4 KiB at a time, and asked the service for each piece: 558 times a second at 1440p.
- **A confined process has a pipe to itself in its own memory** (ADR-0069), as all others do. Firefox's page wakes its own threads through one. It still shares memory with no other program.

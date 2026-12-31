### Graphics guest: programs that share the card are kept apart (DOS-329)

- Each connection's render process has a user of its own, sees no other's processes and may only ask Linux for what it needs. A program that took
  over its own render process could before have reached into another's and seen or changed what it draws.
- When a connection ends, everything that ran for it is killed. A render server that ends takes one connection with it, not all.

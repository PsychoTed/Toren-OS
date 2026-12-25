### Linux programs: a child without a network (ADR-0063, step 3 of 6, third part)

- `clone` with `CLONE_NEWNET` gives the child no network: its process does not get Toren's capability for that, so nothing in it can get out, whatever it does. Chromium's sandbox asks for this.
- Sockets with an abstract name are only found by programs in the same namespace, as on Linux.

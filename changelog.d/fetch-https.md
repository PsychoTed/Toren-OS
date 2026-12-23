### `https` in the shell

- `fetch https://...` shows a page over an encrypted connection (ADR-0059). A server that nobody Toren trusts vouches for, with another name, or with a certificate that has run out is refused, and the shell says which it was. `fetch` is now a program of its own that has the network and nothing else.
- New libraries for programs: `user/toren-net` (the network service's protocol) and `user/toren-web` (connections to web servers).

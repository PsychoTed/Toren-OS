### Linux programs: network

- `TCP_NODELAY` works for Linux programs: small pieces go out at once, and do not wait until the other side has answered to the one before. `net-service` has a call for it that other programs can use as well (`OPTIONS`).

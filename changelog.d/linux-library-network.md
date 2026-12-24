### Linux library: network

- The library knows TCP and UDP sockets (`AF_INET`), with time limits, `poll`, `epoll` and the calls that glibc's and musl's resolvers use. Toren's runtime does not offer them yet (docs/COMPATIBILITY.md).

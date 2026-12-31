### Linux programs read the state of their network sockets from memory

- The network service keeps the state of a socket in a page that its holder can read (`LEND_STATE`). A Linux program that
  waits for the network, such as a browser, no longer asks the service each time it looks at its sockets, and its other
  threads do not wait for the answers.

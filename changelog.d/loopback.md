### Programs can connect to themselves at 127.0.0.1

- **A TCP server at 127.0.0.1 works for Linux and Windows programs**, also without a network. Only the program itself and those that it started reach it, so two apps cannot talk there. Before, `bind` was refused: the updater of Notepad++ hung for ever, and programs that show a page of their own in a browser could not. (DOS-313)
- A program can have 128 sockets that are not on the network, besides the 32 that are.
- **A program can hand a network socket to another of its programs** (`SCM_RIGHTS`), as servers and Windows programs do. No Windows program could use the network before: Wine hands over every socket. (DOS-314)

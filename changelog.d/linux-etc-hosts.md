### Linux: programs know this computer's name

- Installed Linux and Windows programs have an `/etc/hosts` with `localhost` and the name of the computer. Before, a
  program that looked up its own name asked the network's name server for it. Firefox does that when it starts and
  stands still until an answer comes: 20 seconds in a test on a network where nobody answered.

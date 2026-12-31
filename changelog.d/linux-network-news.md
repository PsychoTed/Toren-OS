### Linux programs ask less about their network sockets

- A packet for one socket no longer makes a Linux program ask the network service about every socket that its threads wait
  for. Each socket has a bit of its own in the process's notification, for up to 31 sockets; above that some share one.

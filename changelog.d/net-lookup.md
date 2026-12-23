### Network

- A program can ask port 53 of its own machine (127.0.0.1) with a UDP socket, and `net-service` asks the network's name servers and gives back the whole answer (ADR-0053). It is for Linux programs, which bring their own resolver; none uses it yet.

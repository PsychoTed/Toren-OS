### Network: downloads take less of the processor (DOS-365)

- For every packet, `net-service` looked through all the places for sockets, 576 capabilities and 768 connections, also when one program had one. Now only through those that have been in use.
- It asks its two endpoints for calls only when they have rung, and answers the programs before it sends, so that a packet takes fewer rounds.
- `toren-web` fetches up to 4 KiB in a call instead of 1. In a large file it lets what comes gather for 2 ms, instead of waking up for every packet.

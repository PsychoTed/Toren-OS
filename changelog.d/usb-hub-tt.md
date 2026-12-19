### USB hubs: Linux-style recovery behind hubs

- After a failed address attempt of a full or low speed device behind a high speed hub, the xHCI driver clears the hub's Transaction Translator buffer for EP0 (CLEAR_TT_BUFFER, both directions), as Linux does, and logs the hub's port status.
- 10 ms pause after SET_ADDRESS before the next request (Linux `hub_port_init`).
- The boot hub scan waits up to 10 s (was 4 s), room for three address attempts per port.

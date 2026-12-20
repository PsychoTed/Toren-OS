### USB hubs: one port reset at a time

- The xHCI driver resets one hub port at a time, so only one device is at the default address 0 (as Linux's address0 lock). Before, ports that debounced together were reset in parallel, and every enumeration behind John's Genesys hub overlapped another port's reset and failed (DOS-213); hotplug later, one port at a time, worked.
- The last address attempt behind a hub sends SET_ADDRESS before the first descriptor read (Linux alternates the two orders on retries).
- A failed attempt behind a hub logs the xHC's slot and EP0 contexts; the hub logs its slot context after the hub fields are set.

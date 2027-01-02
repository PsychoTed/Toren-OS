### USB 2 devices are reset one at a time

- The USB driver reset the devices on all root ports together, so two USB 2 devices could answer at the same address before they had got their own. On an HP 17-ak0xx (AMD `1022:7914`) neither was found then, the stick that Toren started from among them, and the log could not be saved (DOS-378). Now a port is reset when the device before it has its address, as was done already behind hubs, and a port whose device is not used is turned off.

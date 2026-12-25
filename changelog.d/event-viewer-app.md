### Apps: Event Viewer

- A new app in the Apps menu, under System, shows what has happened since the computer started: crashes, events, the system log and the hardware log in one list to scroll through, or only what is about system services, programs, the kernel or the hardware. One button leaves only crashes and errors.
- New grant `log-read` (launch grant bit 8), for this app only: a `system-info` that answers the logs and nothing else. An event says whether it is about the kernel, a system service or a program. ABI 0.78.
- Fixed: `log` in the shell showed only the first four fields of an event, so a crash was without its address and reason.

### GUI-037: Session restart

- Restart the session compositor once after input failure while retaining exclusive display and input ownership.
- Reconnect surviving clients using fresh IPC capabilities and return control to the console if recovery fails.

# GUI control protocol

Protocol 2, version 1, with the 16-byte little-endian IPC header. Length counts
bytes after the header. Flags and padding are zero. The first eight payload
bytes carry the connection generation.

| Op | Name | Fields after generation |
| --- | --- | --- |
| 1 | Connect | Empty |
| 2 | Connected | Empty |
| 3 | Configure | width and height as u32 |
| 4 | DrawNext | Empty |
| 5 | Hidden | Empty |
| 6 | Submit | frame u64, buffer u64, reserved memory-object attachment u64, damage x/y/width/height as four u32, reserved u64 |
| 7 | Presented | frame u64, monotonic timestamp u64 |
| 8 | Discarded | frame u64 |
| 9 | Released | frame u64 |
| 10 | Input | key u32 (Tab 1, Shift+Tab 2, Enter 3, Space 4), reserved u32 |
| 11 | PeerLost | Empty |
| 12 | Reconnect | Empty |
| 13 | ClientBudgetAvailable | Empty |

The codec validates message shape. The future compositor still owns geometry,
validates damage against the registered buffer and associates an endpoint with
the current generation. A peer-loss message does not establish a trusted
replacement endpoint. The codec does not configure the IPC event transport.
Frame submission carries an ID and damage only. Version 1 requires the
memory-object attachment field to be zero and rejects attached handles.

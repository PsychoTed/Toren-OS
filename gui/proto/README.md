# GUI control protocol

Protocol 2, version 1, with the 16-byte little-endian IPC header. Length counts
bytes after the header. Flags and padding are zero. The first eight payload
bytes carry the connection generation.

| Op | Direction | Name | Fields after generation |
| --- | --- | --- | --- |
| 1 | Client to compositor | Connect | Empty |
| 2 | Compositor to client | Connected | Empty |
| 3 | Compositor to client | Configure | width and height as u32 |
| 4 | Compositor to client | DrawNext | Empty |
| 5 | Compositor to client | Hidden | Empty |
| 6 | Client to compositor | Submit | frame u64, buffer u64, memory-object attachment slot u64, damage x/y/width/height as four u32, reserved u64 |
| 7 | Compositor to client | Presented | frame u64, monotonic timestamp u64 |
| 8 | Compositor to client | Discarded | frame u64 |
| 9 | Compositor to client | Released | frame u64 |
| 10 | Compositor to client | Input | key u32 (Tab 1, Shift+Tab 2, Enter 3, Space 4), reserved u32 |
| 13 | Compositor to client | ClientBudgetAvailable | Empty |
| 14 | Client to compositor | NextEvent | Empty |
| 15 | Compositor to client | Rejected | reason u64 |

The codec validates message shape. The future compositor still owns geometry,
validates damage against the registered buffer and associates an endpoint with
the current generation. Peer loss comes from the kernel IPC status. Reconnection is a local
transition after the supervisor supplies a replacement endpoint. Opcodes
11 and 12 are reserved and rejected in both directions.
The Submit attachment field is zero, the slot index of the optional single
memory-object capability carried in the IPC descriptor. The receiver
validates that the attachment has only READ and MAP rights before mapping
it. All other messages reject attachments.

## Native IPC demo

Start a dedicated endpoint and both ELF processes from the Toren shell:

```text
pair gui-control gui-control-server gui-control-client
```

The client expects `gui-control: OK`. Connect returns Connected. Two
NextEvent calls receive Configure and DrawNext. Further calls get Rejected
with NoEvent. The other rejection codes are Malformed (1), Session (2),
and PixelTransportUnavailable (4). NoEvent is 3. A Submit without an
attachment receives PixelTransportUnavailable. The demo checks the pixels in
two submissions using the same memory object, closing its mapping before
sending Released. On subsequent polls, the demo reports Discarded because
it has no display backend, then issues one DrawNext according to its own
scheduling policy. The shared session does not schedule frames on release.

For an automated boot test, run `make iso` followed by
`python3 user/check-gui-control.py build/toren-x86_64.iso`. The client checks
the startup exchange and invalid requests. The server confirms that it
observed peer closure.

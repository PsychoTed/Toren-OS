### xHCI port reset and status changes

- Debounce USB 2 root port connections for 100 ms and require a Port
  Status Change event to complete reset. Accept trained SuperSpeed links
  and attempt a bounded warm reset when training stalls.
- Observe port events during a bounded discovery window, including
  connections that arrive after the first scan. Keep port status writes
  limited to the intended reset and change-acknowledgement bits.

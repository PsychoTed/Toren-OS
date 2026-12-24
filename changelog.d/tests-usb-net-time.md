### Tests: `usb-net` is faster and says what went wrong

- The page over HTTPS is 40 KB and the one over HTTP 150 KB, instead of 200 KB each. Most of the time went to showing the pages on the text console (DOS-270).
- `usb-net` and `driver-vm-usb` print how long each step took, find the lines of a page also when a program's log line comes in the middle of one, and say so when Linux in the driver VM has ended (DOS-259).

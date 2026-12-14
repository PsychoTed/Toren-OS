### Userspace xHCI probe lifecycle

- Allocate scratchpad buffers and publish their address array through DCBAA
  entry zero before starting the controller (DOS-115).
- Reuse command and event ring entries across cycle flips. The QEMU probe
  completes 40 commands by MSI and verifies that the controller halts
  (DOS-116).
- Halt the controller with a bounded wait after the probe. Report controller
  status and completion codes on failure (DOS-117).

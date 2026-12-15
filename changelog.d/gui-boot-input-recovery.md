### Tests

- DOS-167, GUI-059: Check USB mouse input, secure attention, framebuffer ownership and recovery after the compositor exhausts its restart allowance during GUI boot.
- GUI-060: Assert the exact USB pointer movement and both left-button transitions.

### Fixed

- Wait for in-flight console drawing before granting the framebuffer to a compositor.

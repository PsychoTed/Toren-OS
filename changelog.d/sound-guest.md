### Sound guest: Linux's sound drivers in a virtual machine of their own (begun)
- `tools/driver-vm` can build a second guest that plays what Toren sends on HD Audio and AC'97 controllers. It has no network, because it could hear the microphone. Tried with imitated controllers in plain QEMU only: Toren does not start it yet, and no image has it.

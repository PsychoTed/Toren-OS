### The driver VM no longer freezes now and then

- With the `hypervisor` feature, a guest could fall asleep with an interrupt already on its way in. If that was its timer, nothing woke it again (DOS-252).
- A guest that touched a refused MSR while an interrupt waited, with interrupts off, repeated the instruction for ever and filled the kernel's heap with exceptions. They now come first (DOS-253).
- A USB device that was unplugged while Linux was sending to it could keep the driver VM's port busy, and the next device was never used (DOS-254).

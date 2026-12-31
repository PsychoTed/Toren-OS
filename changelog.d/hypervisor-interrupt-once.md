### In QEMU without KVM, a guest gets each interrupt once (DOS-330)

- QEMU without KVM can deliver an interrupt that Toren gives a guest twice, which could stop the graphics guest. There it is now given as a virtual
  interrupt instead. Real processors are not affected. This rests on reading how QEMU works: a measurement did not catch the double delivery.

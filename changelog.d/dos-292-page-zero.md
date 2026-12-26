### Kernel: page 0 of memory is never handed out (DOS-292)

- With UEFI firmware the page at physical address 0 could go to a driver as DMA memory. The USB driver takes address 0 as "no memory", so `update` could answer "the USB stick was changed" for a stick that nobody had touched. `log save` and USB network adapters use the same driver and could fail in the same way.

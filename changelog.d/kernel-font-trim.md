### Kernel: smaller console font
- The console font keeps only the pixels around the ink of each character, not the empty rest of the cell: the kernel goes from 664 to 648 KiB. Every character looks the same, pixel for pixel, which the self-test checks.

### Virtual machines: pages of 2 MiB
- A guest's memory and a lent card's registers are mapped with pages of 2 MiB where they fit, in the CPU's nested page tables and in
  the IOMMU's. The tables of a guest with 64 MiB shrink from 36 pages to 5. A window of 256 MiB, as a graphics card has, no longer needs a list
  of 65536 entries in the kernel's heap. On Intel CPUs where a guest could stop the computer with them (CVE-2018-12207), its memory
  keeps pages of 4 KiB.
- Memory objects are made of whole 2 MiB pages while there are any.

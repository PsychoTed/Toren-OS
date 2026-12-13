### Preserve low memory for DMA32

- Search all suitable high-memory buddy orders before using low memory for
  general allocations. Test selection of a larger high-memory block over an
  exact low-memory fit and fallback when high memory is exhausted (DOS-107).

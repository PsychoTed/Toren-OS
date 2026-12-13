### PCI BAR probe recovery

- Log failed BAR or Command restoration and prevent assignment of the
  affected PCI function after the temporary ECAM alias is removed (DOS-085).
- Retain measured BAR attributes, including whether each BAR is prefetchable.

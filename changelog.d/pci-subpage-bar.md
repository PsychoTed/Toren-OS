### Sub-page BARs (DOS-176)

- A driver can map a PCI BAR smaller than 4 KiB, such as the 2 KiB AHCI
  ABAR of many Intel chipsets: the kernel grants the whole page that holds
  it, but only if no other BAR or ROM, no memory the firmware describes and
  no MSI-X structure lies in that page, and the page is inside the upstream
  bridge windows. Otherwise the mapping is denied as before.
- Boot logs each sub-page BAR of a function a driver can be assigned.
- `ahci-driver` finds its ABAR inside the mapped page from BAR5.
- Release kernel +1.3 KiB (504 KiB).

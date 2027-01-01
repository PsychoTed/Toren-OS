### Driver VM: which devices a guest has drivers for

- Each Linux guest now has a list of the PCI devices that its drivers take (`tools/driver-vm/devices`), made from Linux's own tables when it is built. Nobody
  writes the numbers. The list is what will connect a device to the driver package that can be fetched for it (ADR-0071). Nothing in Toren uses it yet.

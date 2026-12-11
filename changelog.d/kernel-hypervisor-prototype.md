### Kernel: internal hypervisor prototype
- Add opt-in x86-64 guest self-tests for Intel EPT and AMD NPT. The guest tests build in a separate target directory and require nested KVM.
- Record hardware-backed prototype results for both CPU vendors, including the timer, x87, allocation accounting and guest instruction restrictions.

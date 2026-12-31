### Switching to a foreign program asks the processor less

* Each CPU remembers whether it has STIBP instead of asking with CPUID at each switch to or from a Linux or Windows
  program. The protection is the same. Under KVM those questions took 2.3 % of all busy time while Steam started.

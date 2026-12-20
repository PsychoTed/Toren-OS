### Tests

- DOS-218: the `pci-revoke` test driver no longer gives up after 5 s. The kernel test may wait up to 5 s for its contention helper before it revokes, so on a loaded host the driver exited first and its exit, not the revocation under test, took the grant back (`revoked=false exited=false`, reproduced exactly with a 6 s delay). The driver now waits up to 60 s as a backstop only, the kernel test ends the driver if it returns early, and a failure prints the driver's exit status.

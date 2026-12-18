### Self-test thread wait (DOS-195)

- `sched::wait_threads` no longer waits for an exact thread count. A thread that had ended before a test began, but was not reaped yet, is counted in the test's baseline. Reaping it during the wait lowered the count below that baseline for good, so the test waited out its whole deadline. This made `caps_smp` fail in CI at about 5.3 s. The wait now ends once there are no more threads than before and none is left to reap. A thread that a test leaks stays live, so it still fails the test.

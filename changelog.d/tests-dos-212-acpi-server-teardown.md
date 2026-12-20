### Tests

- DOS-212: `acpi_server` waits until the server process is fully torn down (threads reaped, frames and capabilities back to the start) before it returns, and fails if anything is left. Its teardown no longer lands inside the next self-test's leak check: `ipc_demo` failed with `objects (4, 0, 0) -> (2, 0, 0)` and ~4,200 frames returned mid-test (8 of 360 runs under load before, 0 of 360 after).

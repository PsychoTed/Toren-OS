### Desktop: the bar shows processor and memory use

- `CPU` and `RAM` in the bar at the top of the desktop now show real numbers, each second, the same as the Performance app does. A click on them opens Performance, or brings its window to the front if it is open already. They can still be dragged to another place.
- The desktop still cannot see which programs run: it gets a `system-info` capability that only answers the new `sys_info` kind 16 (ABI 0.76), with the total processor time and memory.
- The bar is no longer drawn again each second under a full-screen window, where it cannot be seen. This includes the clock.
- Kernel self-test: the check that the Performance app's capability is a limited one was made, but its result was not used, so the test could not fail on it. It counts now, for the new capability too.

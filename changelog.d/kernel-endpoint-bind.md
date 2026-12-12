### One wait for many endpoints (ABI 0.11, GUI-017)
- New syscall `endpoint_bind` (26): an endpoint raises bits in a notification when a call is queued or its last sender goes (and at once if calls are waiting or no sender is left). A compositor binds one bit per client and its input to one notification and sleeps in `notify_wait` instead of polling every endpoint each millisecond (ADR-0019 idle at zero CPU).
- New self-test `endpoint_bind` (68 in total); `user_caps` now expects syscall 27 to be unknown.

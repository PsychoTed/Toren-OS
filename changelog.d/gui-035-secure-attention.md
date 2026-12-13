### GUI-035: Secure attention

- Decide ADR-0025 and add a raw-key secure attention detector and trusted placeholder.
- Clear modifier state and exit with input failure status on queue overflow.
- Preserve normal key events and release client key state before activating secure attention (GUI-036).

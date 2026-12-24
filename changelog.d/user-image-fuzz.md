### The image decoder is fuzzed in CI

- A new CI job feeds the image decoder damaged and forged PNG files (GUI-162, #638).
- It found that a file with too few rows is accepted, and that the missing rows then show what was in the output memory before. That memory is new and empty today, so nothing leaked. The decoder now clears it first.

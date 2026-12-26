### File service

- A file that the user picked can be given to a Linux program as a file that it reads, writes and maps like its own, and nothing around it (ADR-0065, step 9). It can be written only if the user picked it as the place to save to, and it is gone at once when it is taken back. Nothing uses it yet.

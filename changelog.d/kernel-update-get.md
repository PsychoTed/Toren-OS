### Download an update (ADR-0058, step 4)
- `update get` downloads the newer version, if there is one, and installs it as from a USB stick: `updater` checks both signatures and the whole file, and asks for the code. Until there is a notice key it says that it cannot check.
- The file service keeps the highest security version that has worked on this computer. If the user goes back to the previous Toren, that one no longer installs a version with a hole that a later one closed (ABI `lowest-security`).
- ABI `update-from-memory`: launcher operation 11 takes the update file in the caller's memory. The kernel gives `updater` a copy that no program can write.

### Driver VM: a driver package for NVIDIA's graphics cards

- The graphics guest for the GTX 16 and RTX 20 series is now built, started in QEMU and published by GitHub, as a package of 26 MB beside Toren, with its source
  and licenses (ADR-0071, section 3). Two builds give the same bytes. Toren does not fetch it yet.
- `build-renderer.sh` no longer puts the folder it was built in into the library, and a build that stopped halfway is done again.

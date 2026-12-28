### Releases built on GitHub
- The workflow `release` builds the ISO of a version from a prepared, tested commit on `main`, installs it in QEMU, and makes a draft
  release that the owner tries and publishes ([docs/RELEASE.md](docs/RELEASE.md)). With the ISO come the licenses, the source of
  the driver VM's Linux, and checksums. Wine is left out until its source can be published with it.
- `make release-prepare VERSION=0.5` collects the changelog and gives the system the version.
- Every ISO has the licenses of Toren, the boot loader, the fonts and all linked crates in `licenses/toren.txt` (`tools/licenses.py`).
  A crate without a license stops the build.

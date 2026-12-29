### Releases can have Wine, with its source
- `tools/app-bundle/sources.py` collects the source of the Linux apps on an ISO: Wine, Mono, Gecko and Flathub's runtime, with patches and
  build files. The app's and the runtime's own manifests say what that is, so it is exactly the versions on the ISO, and every
  archive and commit is checked against them.
- The workflow `release` puts Wine on the ISO again, and its source beside it. It makes no release if a single part is missing.

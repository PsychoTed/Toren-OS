### Wine comes with Toren

- The installer puts Wine and what it needs on the disk, also for .NET programs, so Windows programs need nothing from the
  internet first.
  They are Flathub's packages, unchanged and checked against its signature, and the app library updates and removes them like
  any other app.
- `make iso` fetches them from Flathub and makes an ISO of about 610 MB. `make iso LINUX_APPS=` leaves them out.

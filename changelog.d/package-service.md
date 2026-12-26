### App library

- The service behind the app library's window (ADR-0065, step 7): it finds, installs and removes Linux apps, one thing at a time, says how far it is and can be stopped. It has the internet and the folder `/apps`, and nothing else of the user's. A program needs the new grant `packages` (bit 9) to ask it.

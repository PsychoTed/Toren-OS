### App library

- **Linux apps can be updated** (ADR-0065, step 8). The app library says which installed apps have a newer version, and has "Update" for one and "Update all" for the rest; `apps update` does the same in the terminal. Nothing is updated unless the user asks.
- An app that runs when it is updated or removed keeps its files until it ends.

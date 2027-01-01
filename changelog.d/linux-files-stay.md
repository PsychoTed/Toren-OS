### Linux and Windows apps start faster the second time

- **What an app read from the disk stays in memory when it ends** (ADR-0066). Before, every start read all of it again: about 450 MB for Firefox. When other programs need the memory they get it, so less memory
  looks free after an app was open, but none is missing.
- **No app can find out what another has read.** Each only gets back what it read itself, also where two apps use the same libraries.

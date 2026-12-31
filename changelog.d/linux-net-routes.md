### Windows programs find the computer's network card

- `/proc/net/route` and `/proc/net/dev` are there for Linux programs. Wine reads them, and without them every Windows program that asked which network cards there are got an error
  (`GetAdaptersAddresses`, `GetAdaptersInfo`, `GetBestInterface`). Steam asks for them.
- The option `TCP_SYNCNT` is accepted, and changes nothing.

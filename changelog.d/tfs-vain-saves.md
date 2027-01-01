### A full disk no longer saves again and again for requests that have no room

- When a request found no room, the file service first made free what other changes had given back, which takes some 32 saves. A program that kept making small changes on a full disk, such as new names, and kept failing to add something, caused them every time. Now the service does it only if there is more room than when the last request failed, or if at least 256 KiB wait.

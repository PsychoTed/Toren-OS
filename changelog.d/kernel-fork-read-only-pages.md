### Copies of a Linux program need less memory

- When a Linux program starts a copy of itself (`fork`), Toren no longer sets memory aside for pages that nobody may write
  to, such as code. Chromium's later processes could not always start on a machine with 4 GiB because of it.
- A write still never fails. If the program asks for the right to write to such a page later, the memory is set aside then,
  or `mem_protect` answers `NO_MEMORY` (ABI 0.72). Programs made for Toren cannot get that answer.

### Linux programs: a connection to the program itself is on its way first

- A program that does not wait is now told that a connection at 127.0.0.1 is on its way (`EINPROGRESS`), as on Linux, and not that it is there
  already. Chromium in Wine waits for an event that comes only then, so the two parts of Steam's client never found each other.

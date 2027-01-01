### Long messages between Linux programs go in one piece

- What a Linux program hands to another, or gets from it, went through the service in pieces of 4 KiB if one of them is confined or the message is long. Now each process has memory together with the service for that (ADR-0083). Firefox hands over each piece of a film like this.

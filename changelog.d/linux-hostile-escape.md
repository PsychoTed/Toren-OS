### A hostile program that tries to break out of the lock

A test program locks itself in as Chromium's zygote does, is then taken over, and calls Toren straight from the
runtime's own code, past the library (ADR-0063, step 5). It goes through its whole capability table and tries, by hand,
to reach files and the services that the Linux programs share: by name and by number, directly and through the service,
to connect, to signal another program, to reach the window server, and to send on a file it does not have. Before the
lock almost everything works; after it, every attempt is refused, the ones the library never makes end the process, and
no capability can be widened. What it starts is confined too. It runs in a QEMU case of its own, `linux-confine`,
because sweeping the whole capability table is too slow under TCG to share the `linux-shell` case's time budget.

### App library: a session bus for each app

- **KDE apps such as KMines start with `apps run`.** Each installed app has a session bus (D-Bus) of its own, which only its own
  processes reach. It is a new library, `linux/bus`, written from the specification and compared with `dbus-daemon` in its tests.

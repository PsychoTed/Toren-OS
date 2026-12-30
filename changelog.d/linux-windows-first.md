### The first Windows program does not wait for its `C:`

- Wine makes the `C:` for the next new Windows program 20 seconds after the desktop has started, if there is none yet. Before, that began when the user
  started the first one, who then waited for all of it.

### The log no longer says that a running Windows program ended

- When a Windows program started another one, `apps log` said that the first had ended. Wine starts programs from a short-lived copy of the one that asks, and it was the copy that ended.

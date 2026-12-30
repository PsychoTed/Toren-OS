### Room on the disk is free again soon after an app is removed

- TFS keeps the room of what was removed until 32 more saves are done. On a computer where nothing else changed they did not come, so the app library could say that the disk was full right after an app was removed, or after an installation that broke off. Now the file service makes those saves itself when much room waits, and the app library asks for them before it says that something does not fit.
- If the disk becomes full during an installation, the app library says so, instead of "error 7".

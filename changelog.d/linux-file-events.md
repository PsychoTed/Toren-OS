### Linux programs tell of their files only what somebody wants to hear

- When one program watches a folder with `inotify`, the others tell the service what they do with their files. Now each asks once per open file what anybody wants to hear of it, and is quiet about the rest. Firefox told of every read and write of its databases and its cache, about 390 times a second while a film was loading, with all its threads waiting.

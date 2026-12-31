### Linux: programs ask the file service less often

- A Linux or Windows program keeps what the file service has said about names and files, and uses it again until something there changes. The service counts the changes on a page of memory
  that the program can only read (ADR-0079, `TREE_COUNTS`). An app sees nothing there of files that it has not been told about.
- Opening, reading and changing a file still go to the service each time, so a permission that is taken away ends at once.

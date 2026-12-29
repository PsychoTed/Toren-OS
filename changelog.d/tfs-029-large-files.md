### TFS: large files are removed in steps (TFS-029)
- **Removing a large file no longer takes memory that grows with the file.** A file of more than 64 MiB is gone at once for everybody, and
  its content is removed in the background, 64 MiB in each transaction. After a restart that goes on. Before, everything went in one
  transaction, which took 54 MiB of memory for a file of 2 GiB, and as much more for a larger one. Now it is 1.8 MiB for any size.
- **Making a large file much smaller, or writing it anew, takes the same steps** before the request is answered.
- **Many files that are removed together** (a folder in the trash, an app) are spread over several transactions by their size too, not only
  by their number.
- **A mount does not wait** for what is left of removed files. It takes one step, and the rest goes in the background.
- No change of the format. Removing a snapshot is still one transaction.

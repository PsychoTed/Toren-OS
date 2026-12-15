### TFS

- tfs-server creates files with 16 KiB chunks: with one commit per request, small appends now fill about 76 % of the 8 MiB RAM pool instead of 48 % (every write rewrites its chunks whole and freed blocks wait 32 commits).

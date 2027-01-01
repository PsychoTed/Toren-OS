### TFS: writing takes less of the processor (DOS-368)

- Before every write TFS looked through everything that was not on the disk yet four times, to know that there is room. Now once, with the same answer. In an installation of Firefox `tfs-server` takes 14 % less processor time.

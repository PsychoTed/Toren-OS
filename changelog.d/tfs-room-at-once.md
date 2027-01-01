### A full disk has room again as soon as a file is removed

- What a removed file takes is not free until TFS has saved 32 more times, so that older states stay whole. On a full disk nothing could be saved any more, or only after a while, and the disk stayed full. Now a change that there is no room for lets the file service make those saves first, as many as it needs, and is then tried again (DOS-357).

# ADR-0079: Linux programs keep what they were told about files, until it changes

- **Status:** Proposal
- **Type:** File protocol, security boundary, performance
- **Date:** 2026-12-31
- **Builds on:** [ADR-0063](0063-confining-chromiums-processes.md) (doors), [ADR-0065](0065-an-app-library-with-flathub.md) (apps, picked files, the home),
  [ADR-0066](0066-linux-programs-share-the-file-pages-that-they-read.md) (shared file pages)

## Why

Each question about a file, such as "is there something with this name", goes to `tfs-server`. On a ThinkPad with an i5-3230M, in QEMU with KVM, one takes 0.10 ms when nothing
else runs and 0.19 to 0.31 ms while Steam starts. Linux answers from its own memory in about a thousandth of a millisecond.

Wine asks a lot. While Steam for Windows starts, one of its threads goes through `C:\windows` file by file. In 270 seconds `steam.exe` alone asked
697,000 questions, most of them about the same names and folders again. That is most of the time in which nothing seems to happen.

## Decision

1. The Linux library keeps the answers about names, about what a file is (`stat`), about where links lead and about what a folder contains, and uses them again as long as they are true.
2. `tfs-server` says when they are not, with **counts on a page of memory** that the program can read and only the server can write (`TREE_COUNTS`). There is one
   page for each opened folder ("tree"). An app has its own, and never sees that of another app.
3. The page has 512 counts. The first is for the whole tree. Each node has one of the others, by its number, which it shares with some more nodes.
4. TFS notes each file and folder that changes. Before the server answers anybody again, it raises the counts of those nodes, in each tree **whose program has been told about that node**.
5. The library reads the counts before it asks, and once more before it uses the answer. If the tree's count or the node's is another one by then, it asks again.

A program that asks fewer than 32 questions never gets a page.

### What is never kept

- **The right to do anything.** Opening, reading, writing, creating, renaming and removing always go to the server, which checks them as before. What is kept only answers what
  something is called and what it looks like.
- The user's picked files' own folder, which is not on the disk.
- Anything in a program that is confined (ADR-0063). Its door does not give the page, so it asks each time.

## What an app can find out

The page is new knowledge for the app, so it matters what is on it.

- **Changes to files that it has not been told about do not show**, neither in the node's count nor in the tree's. A test compares the whole page before and after such changes.
- **For what it has been told about, it learns nothing new, but sooner.** It could ask about each of these files as often as it wanted before. Now it sees at once that something
  changed, without asking, and more exactly in time than the tenth of a millisecond that a question takes. This matters where an app shares a folder with others, such as the user's files when the user
  has opened them. It can then tell how often another app writes to a file there that it knows. It could see that before from the time of the change, but not each write.
- **It does not see who changed something or what**, only that a count went up.
- The tree's count goes up when the server forgets which nodes the program knows (after 2048 of them), when the home is opened or closed, and when an unsaved change had to be dropped
  after an error. The last one can come from a fault in somebody else's change, and says no more than that there was one.

## When access is taken away

- **The home is closed:** the tree's count goes up before the close is confirmed. The next question goes to the server, which refuses it.
- **A picked file's permission is taken back:** the count of that file goes up in the trees that have it.
- **The app's tree is closed, or lost after an error:** the server takes back the page, and the program sees zeros. Zero means that nothing may be kept.
- **A program gets other capabilities**, as when it is confined: it forgets everything.

## Names that are not there

That there is nothing with a name is an answer about the *folder*. So it is kept with the folder's count, which goes up when any name comes or goes in it: through another
program, another app, Files, a file put back from the trash or an error that dropped a change. A name is only kept as missing when the server has just said something about the folder too.

## Order between processors

- The server raises the counts while it still holds the lock around the file system, so before anybody can get an answer that shows the change.
- The library reads all counts *before* it asks. A change that comes in between makes the answer look older than it is, which costs one more question and is never wrong.
- The counts are 64 bits and only go up, so none comes back to an old value.
- If `tfs-server` ends, its pages go with it and the program sees zeros. A new server makes new pages, and a program's old capabilities do not lead there.

A program that uses an answer at the same moment as another one changes the file can get the old one. So can one that asks, since the answer may be on its way when the change
comes. As before, whoever knows that a change is done also sees it.

## How it is tested

- A random test lets three clients and somebody outside change the same folders (create, write, rename, link, remove, permissions). After each change, what each client says is compared with what one
  says who never keeps anything. All answers must be equal.
- All other tests of the Linux library against the server run with the counts on.
- There are tests of their own for each part of "When access is taken away" and for what an app can find out.

## What it gives

Steam for Windows on the ThinkPad above, from the same disk with 5 GB, seconds after the click (one start of each, 2026-12-31):

| | Before | After |
|---|---|---|
| First window | 412 | 188 |
| Sign-in window drawn | 562 | 318 |
| QR code in it | 607 | 358 |
| Processor time of the whole virtual machine at the sign-in window | 1696 | 1028 |
| Memory in use then | 67 % | 68 % |

It costs one page for each tree in `tfs-server`, and in each program that asks much at most a few hundred KiB for the answers.

## Amendment, 2027-01-01: what is in files

A browser takes a film in a file apart by looking for each picture (`lseek`) and reading a few KiB there. Each of these pairs was up to five questions to other
programs: two about the position, which the service for Linux programs kept because the file had come from another process, and three to `tfs-server` for 8 KiB. On the
ThinkPad, Firefox stood still for about a second at each key frame of a 1440p film that it had already fetched. On Linux the same takes 6 to 15 ms.

- **The position comes back.** When a process asks about a position and is the only one left that has the open file, the service says so, and the process keeps the
  position itself, as it does for files that it opened. It tells the service when it gives the file to somebody else. Nobody else can get the file any other way.
- **Small reads are read ahead.** When a program reads less than 64 KiB, near where it read in the same file just before, the library asks for 64 KiB and keeps them (two such
  parts in a process, 128 KiB at most). They are worth something for as long as the file's count stays, like all other answers: each write raises it. If a part
  was of no use before the file changed, nothing is read ahead for the next eight reads.
- **Memory that programs share** (`TREE_MAP`) changes without anybody hearing of it. So the count goes up when a program gets such memory to write in, and from then on the
  server says with each answer that it must not be kept.

`linux/tests/programs/speed.rs`, 40 pieces of 8 KiB, each looked for, in QEMU without KVM: 23.7 ms before, 7.8 ms after, both for a file that the program has opened itself and for
one from another process.

## Considered

- **Keep answers for a short time**, such as a second. Simple, but wrong for that second. Programs that make a file and look for it from another process would fail now and then.
- **One count for the whole disk.** An app would see that somebody else does something, and all answers would be asked for again at each change.
- **Messages to the programs about changes.** They would have to wait for them, and the server for slow programs.
- **Fewer or faster questions only.** Worth doing too, but a question between two processes never gets near the cost of reading memory.

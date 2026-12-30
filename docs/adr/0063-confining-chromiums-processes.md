# ADR-0063: Chromium's processes are confined by taking away their capabilities

- **Status:** Decided (John, 2026-12-25)
- **Type:** Security policy, architecture
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md) (requirement 10), [ADR-0027](0027-app-sandboxing-policy.md) (item 8), [ADR-0032](0032-network-stack-and-browser-track.md) (section 4), [ADR-0050](0050-a-copy-of-a-process-shares-its-pages.md), [ADR-0051](0051-a-service-for-what-linux-programs-share.md)
- **Date:** 2026-12-25

## Context

Chromium runs web pages in processes of their own (renderers) and assumes that a hostile page can take one over. The renderer
must then reach nothing but the browser process, which decides what the page may have. Chromium brings the rules, and the
operating system has to enforce them. On Toren Chromium runs with `--no-sandbox`, so nothing does.

**What Chromium does on Linux** (sources below):

| Layer | How | Who gets it |
|---|---|---|
| 1: reach nothing | The zygote, which all renderers are copies of, starts with `clone` and `CLONE_NEWUSER`, `CLONE_NEWPID` and `CLONE_NEWNET`. It loads what renderers need, has a child that shares its file system state call `chroot("/proc/self/fdinfo/")`, checks that no folder is open, and gives up its Linux capabilities | Renderers, some utility processes |
| 2: fewer ways into the kernel | A seccomp-BPF filter for system calls | The same, and the GPU process, which has only this |

The network process has a sandbox that is off by default on Linux. Without layer 1 Chromium refuses to start, unless it
gets `--no-sandbox`.

**What the processes hold on Toren** (`main` at 00b5f762). Every copy of a Linux process gets the same as its original
(`copy` in `user/linux-runtime/src/target/host.rs`):

| Capability | What a hostile page could do with it today |
|---|---|
| `files` | Read and change everything in `/linux`: cookies, saved passwords, the files of other Linux programs |
| `net` | Connect to anything that the command may reach |
| `requests` | Ask the service of the command (ADR-0051): signal the other programs, see them in `/proc`, connect to their named sockets and to the window server |
| `input`, `console` | Read and change what is typed in the terminal, and write there |
| `copier` | Start copies of itself, until the shared budget is used up |
| `new-code` | Make code. JavaScript compilers need it |

There is a second way to the files. The service has `files` too, and answers `Lookup`, `ReadFile`, `WriteFile` and `Create` for any process that asks
(`answer` in `linux/src/shared/group.rs`). That was right while all programs of a command had the same rights. Taking `files` away from a renderer would
change nothing as long as the service reads files for it.

**Where a limit can be.** The Linux library is in the program's own process, and whoever takes over the program has the library too. So a
check in the library stops nobody. Limits that hold are in other processes and in the kernel: which capabilities the process has, and what the services answer it.

## Decision

1. **A confined process is one that has lost its capabilities for good.** Nothing in it is trusted, the library included. This is what it has:

   | Has | Does not have |
   |---|---|
   | `requests`, marked as confined in the service (point 3) | `files` for the folder; instead one for single files (point 4) |
   | `wake`, its own memory and threads | `net`, and so no way to open a connection |
   | Memory, pipes and sockets that another process has handed to it | `input` and `console`. It reads the end of the input, and what it writes to the terminal is thrown away |
   | `new-code`, for JavaScript | Anything of the desktop |
   | `copier`, only in the zygote and what it starts (see "What is left") | |

2. **Chromium's own Linux calls are the trigger, and each really takes something away.** Chromium stays unmodified, and the moment is the right one: after
   it has loaded what it needs, and before it has seen a page.

   | Linux call | What happens on Toren |
   |---|---|
   | `clone` with `CLONE_NEWNET` | The copy does not get `net`. `process_clone` lists what a copy gets, so it never had it |
   | `clone` with `CLONE_NEWPID` | The service gives the copy a view of its own: it sees and signals only itself and what it starts. Numbers in messages are translated |
   | `clone` or `unshare` with `CLONE_NEWUSER`, `capset`, writing `uid_map`, `gid_map`, `setgroups` | Bookkeeping, so that Chromium's own checks agree. There is no user with more rights on Toren, so nothing is given |
   | `chroot` to an empty folder | The process becomes confined: points 3 and 4, then `files`, `input` and `console` are closed. No call gives them back |
   | `chroot` to any other folder | `EPERM` |
   | seccomp | Not there, and says so (`EINVAL`). See "Alternatives". Changed by the [amendment](#amendment-2026-12-29-programs-that-lock-themselves-in-with-a-filter) |

   A call succeeds only when the capabilities are gone. If a step fails, the call fails, and Chromium ends. It never goes on without the lock. Everything that these processes start is
   confined from its first instruction.

3. **The service of the command keeps the mark, and answers a confined process only what is on a list.** On it are things that the process holds already: pipes, sockets without a name,
   memory files, timers, its own signals and children. Everything else is refused: files by name or number, named sockets, the window server, watching folders, the
   terminal, and programs outside its view. The list says what is allowed, so a request that somebody adds later is refused until it has been thought about. The
   mark goes with every copy and is never removed.

4. **Files that are already open come through a narrow door.** Linux lets a process go on using open files after `chroot`, and Chromium needs that for its program file, which is loaded when it is
   touched ([ADR-0061](0061-files-are-loaded-when-a-program-touches-them.md)), and for files that the browser process opens for it.
   - `tfs-server` gets a new kind of capability: it reaches a list of files by number, each to read or to read and write. It cannot look up, list, create, rename or remove anything.
   - The service asks for it, with what the process has open or mapped at `chroot`.
   - When another process sends an open file over a socket, the service adds that file, but only with a right that the sender has itself.
   - It can neither send nor receive a socket for the network. Otherwise it could send one to itself, lock itself in, and then receive it.
   - Each process has its own list. A copy gets a copy of the list. Otherwise one page could read a file that the user gave to another.

5. **The browser as a whole is one box.** It gets a folder of its own as `/`, not the shared `/linux`, so that no other Linux program can read its cookies and it cannot read theirs. It gets
   `net` with `connect` only, so web pages cannot reach the home network ([ADR-0053](0053-tcp-and-udp-for-programs.md)). The user's own files come through the
   powerbox ([ADR-0037](0037-powerbox-file-open-and-save.md)).

6. **As a second layer, the kernel gets a way for a process to give up system calls,** for good and for all its copies. A confined process needs perhaps half of the 59 calls (an estimate; most of the others are for drivers and the desktop). This does what seccomp
   does for Chromium on Linux, with a fixed list instead of a program that the kernel runs. It is the only kernel change here.

7. **No logins before the lock holds.** Until steps 1 to 5 below are done, Chromium is for test pages that we trust. After that, no menu entry or start script of Toren passes `--no-sandbox`.

## Steps, one small pull request each

1. The service: the mark, the list, the view of its own (point 3).
2. `tfs-server`: the door for single files (point 4).
3. The library: the Linux calls (point 2). Compared with real Linux in the test host, as all others.
4. A folder of its own for the browser (point 5).
5. **The hostile test, on Toren in QEMU.** A test program goes the same way as Chromium's zygote and then stops being polite: it calls Toren directly, past the library. It goes through every number in its
   capability table and compares with the list in point 1. It tries to open a file by name and by number, directly and through the service, to connect, to signal the browser, to reach the window
   server, and to send on a file that it does not have. Each has to fail. Then Chromium itself starts without `--no-sandbox`, and its renderers' tables are compared with the same list.
6. The kernel: giving up system calls (point 6), with the same test for each call that is gone.

All six steps are built. Step 6 is `give_up_syscalls` (syscall 59, ABI 0.82): a Linux program that has locked itself in gives up the kernel calls it no longer needs, for good and for every copy it makes. The hostile test (step 5) now checks that each given-up call returns `NOT_SUPPORTED` after the lock, in the locked process and in a copy it starts. With the lock complete, the rule in point 7 applies: no menu entry or start script passes `--no-sandbox`. The list of calls a confined browser actually keeps, and separate lists for the GPU and network processes, are a later refinement (see "what not").

## What this protects against, and what not

If a page takes over its renderer, it has what the browser process gives that page, and the files, network, terminal and windows of others are out of reach. Not covered:

- **The browser, GPU and network processes have all that the box has.** A fault in one of them that a page can reach gives the attacker the browser's cookies and network, but not the rest of Toren. For the GPU
  process this is weaker than on Linux, where it has a seccomp filter. Giving the last two only what they need comes later; Chromium's Fuchsia version shows a list for each.
- **What the browser gives a page.** Chromium's own checks keep one site from getting another's cookies. They are Chromium's code, not Toren's.
- **Faults in the kernel, the service and `tfs-server`.** They still read what a confined process sends.
- **Using things up.** A renderer can keep the service busy, or use up the budget for processes with `copier`. The browser gets slow or ends, and nobody gets more rights. When renderers can be told
  from the zygote, they lose `copier` too.
- **Side channels** between processes and between two threads of a core
  ([#858](https://github.com/PsychoTed/Toren-OS/issues/858)). The roadmap has that before the browser.
- **Memory that a copy starts with.** The runtime's memory is copied, and stays through `execve`. It must not hold contents of files or messages when the zygote starts. Step 1 has to check that.

## Amendment 2026-12-29: programs that lock themselves in with a filter

**What was wrong** (DOS-306). Point 2 said that other programs get the same protection "as far as they use the same calls". Firefox does not: it asks for seccomp first, and without it turns its whole sandbox
off. So every web page in Firefox ran with the browser's files, network and passwords. Confirmed with Firefox 162 on Toren.

**Decision.** John, 2026-12-29: a program must not be able to open and close the door as it likes, and the answer has to hold for all programs, not for one browser.

1. **A seccomp filter is a request for the lock of point 1.** The library runs filters, since browsers need their answers (`SIGSYS`, for calls that another process makes for them). It never counts them as protection:
   whoever takes the program over has the library too. The call succeeds only when the capabilities are gone, in the service, `tfs-server` and the kernel, as for `chroot`.
2. **The library decides from the filter, not from who asks.** It works out which calls the filter could ever allow, for any arguments. If none of the calls that open, run, make or change something by its name is among them, the process loses what
   `chroot` to an empty folder takes. If it can also never connect, it loses `net`. Every other first filter gets `EINVAL`, and nothing changes. Where it cannot tell, it assumes
   that the filter allows the call: files are then refused the lock, and the network stays. A yes always comes after the capabilities are gone.
3. **One direction only.** Nothing gives a capability or a call back, and later filters can only be stricter. There is no switch for a program, by name or otherwise.
4. **`chroot` for another process.** Firefox has a helper that shares its folder state call `chroot`. The helper cannot lock another process in. It gets a yes only when the service knows that all that share the folder are locked in already. The order that Firefox uses is that one.
5. **`chroot` no longer needs a process without network.** The network is a right of its own, as on Linux: `CLONE_NEWNET` or a filter takes it.
6. **Several threads.** Firefox has them when it locks itself in, and `give_up_syscalls` takes calls only from a process with one, so that no processor keeps an old list. The kernel does not change. A program in a namespace for users of its
   own is about to lock itself in, so the runtime gives the calls up before the second thread starts. It keeps 41 and 54, for the terminal, which are refused after the lock because their capability is gone. A process with several threads that did not
   do this is refused the lock: both layers, or neither. What the runtime left on the stacks of all threads is wiped before the call returns.

**Not covered.** What a filter stops beyond files, names, input, terminal, other programs and network is only the library's word, for example new processes (`copier`) or making memory executable. A process may go on using a graphics card that it had open before the lock, as
Firefox's and Chromium's do on Linux. The rules decide for the process as a whole, so a program with many threads and a filter for one of them gets `EINVAL`.

Chromium's process for graphics, and those for sound and printing, still have the rights of the browser, as "What this protects against" says. They have a filter on Linux, and a helper that opens files for them and has a filter that allows that. Rule 2 refuses it, and
Chromium ends when a filter is refused. So the zygote that these come from, and only that one, hears that there are no filters. Locking them in for real needs a lock that leaves some files, and is a step of its own.

**Tests.** `filtered` compares filters with real Linux and tries what must be refused. The hostile program of step 5 goes the same way in with a filter, while other threads run, and has the same list of attempts refused. Firefox 162 says yes to every line about its sandbox, with no refused calls, and shows a page.

## Alternatives considered

- **Say yes to the Linux calls and do nothing.** Chromium would start and report a sandbox that is not there. Worse than `--no-sandbox`, which at least is honest.
- **Check in the library.** The same in practice: the attacker is in the same process.
- **Namespaces, `chroot` and seccomp in the kernel, as on Linux.** Much code in ring 0, for a system where programs start with everything and have to be locked in afterwards. On Toren a process has only what it was given.
- **Run Chromium's seccomp filters in the library.** They would hold against nobody (see above) and cost time at each system call. To be looked at again if Chromium turns out to need them to start, but
  never counted as protection. (Looked at again for Firefox, see the amendment. They run there, and are not counted.)
- **Run them in the kernel.** An interpreter for programs from user mode in ring 0 is what we want to avoid. Point 6 gives most of the use.
- **Change Chromium** to call Toren directly, as its versions for Fuchsia and OpenBSD do. Cleaner, and it could treat each kind of process by itself. But then we would have to build and publish Chromium with every
  security update. ADR-0032 rejected a port because the work is out of proportion for a small team. If upstream ever takes a Toren version, the same capabilities serve it.
- **Decide from the command line** (`--type=renderer`). Renderers are copies of the zygote and have no command line of their own.
- **Chromium in a virtual machine.** Protects Toren, but not one page from another inside, and costs much memory. Stays as the fallback (ADR-0017).

## Consequences and accepted drawbacks

- Other programs that lock themselves in the same way get the same protection, for example Firefox and Electron apps, as far as they use the same calls. Those that need other uses of namespaces, such as Flatpak's
  `bwrap`, get an error and not a pretence.
- The service is now a boundary between programs of one command, and not only a place for what they share. Its messages need fuzzing.
- Sending an open file to a confined process costs one more message to `tfs-server`.
- Without seccomp, Chromium's own status page will probably say that the sandbox is not complete.

## To check when the work starts

What is said about Chromium is from its documentation and source, not from a run on Toren without `--no-sandbox`.

- Whether renderers of the version that we run start when seccomp is not there. The source has a path for it.
- Which system calls and files a renderer uses after `chroot`, from a trace on Linux.

## Sources

Read 2026-12-25. Those marked * are older versions of the file.

- [Linux sandboxing](https://chromium.googlesource.com/chromium/src/+/404ca6f/docs/linux_sandboxing.md)*, [zygote](https://chromium.googlesource.com/chromium/src/+/main/docs/linux/zygote.md), [design of the sandbox](https://chromium.googlesource.com/chromium/src/+/refs/heads/lkgr/docs/design/sandbox.md)
- [`zygote_main_linux.cc`](https://chromium.googlesource.com/chromium/src/+/refs/heads/main/content/zygote/zygote_main_linux.cc), [`credentials.cc`](https://chromium.googlesource.com/chromium/src.git/+/main/sandbox/linux/services/credentials.cc) (`chroot` and its checks), [`namespace_sandbox.cc`](https://chromium.googlesource.com/chromium/src.git/+/49cea54a/sandbox/linux/services/namespace_sandbox.cc)*, [`sandbox_linux.cc`](https://chromium.googlesource.com/chromium/src/+/lkgr-android-internal/sandbox/policy/linux/sandbox_linux.cc)*, [`zygote_host_impl_linux.cc`](https://chromium.googlesource.com/chromium/src/+/a753229/content/browser/zygote_host/zygote_host_impl_linux.cc)* ("No usable sandbox")
- [`features.cc`](https://chromium.googlesource.com/codesearch/chromium/src/+/HEAD/sandbox/policy/features.cc) (`kNetworkServiceSandbox` is off by default)
- [What Chromium protects when a renderer is taken over](https://chromium.googlesource.com/chromium/src/+/main/docs/security/compromised-renderers.md)
- Capabilities for each kind of process: [Fuchsia](https://chromium.googlesource.com/chromium/src/+/aa6dc33d901b79097eb7440d2e201ecdf56db341/sandbox/policy/fuchsia/sandbox_policy_fuchsia.cc)*. `pledge` and `unveil`: [OpenBSD's patch, as FreeBSD's ports carry it](https://cgit.freebsd.org/ports/plain/devel/electron37/files/patch-sandbox_policy_openbsd_sandbox__openbsd.cc)

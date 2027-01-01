# ADR-0046: Logs for crashes, the system and the hardware

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture, security policy
- **Supplements:** [ADR-0006](0006-i18n-and-events.md), [ADR-0038](0038-filesystem-layout-and-volume-names.md) (`/logs`)
- **Date:** 2026-12-22

## Context

When something goes wrong on a real machine, the log is often half the answer. Today:

- The event log holds the latest 32 events. A crash shows a process id but not which program it was, a page fault
  loses its reason (DOS-248), and a panic in a program leaves no event at all.
- What the kernel and the drivers print goes to the text console, which the desktop hides (GUI-080). Most test
  machines have no serial port.
- Everything is gone after a restart. Only the hardware test can save a log to a USB stick.
- The drivers say little about what they do, and there is no way to ask one for more.

## Decision

### 1. Three logs, one command

| Log | Holds | On |
|---|---|---|
| Events (`log`) | What happened, as stable codes and fields. A crash names the program, the cause and the place in its code | Always |
| System log (`log system`) | The text lines of the kernel, the drivers and the system services, with time and program | Always |
| Hardware log (`log hw`) | What the kernel and the drivers do with the hardware, step by step | From the start, unless the user has turned it off |

The hardware log was off until asked for at first. Since 2026-12-23 (John) it is on from the start in every boot, for as
long as Toren is in development: the log is then there when something has gone wrong. **To be decided again before 1.0.**

The setting `system.hardware_log` (the page Logs in Settings, or `settings set`) turns it on or off now and after each
start. The kernel cannot read settings, so the first shell or log worker of a boot applies the choice, and the start
itself is always logged. `log hw on|off` in the shell lasts until the next start. The boot entry below has the log on
whatever is saved.

The boot entry ("Log issues", `hwlog log-start` on the boot line) also shows each line on the screen, where a photo
can be taken of it: a machine whose USB fails has no keyboard to type a command on and no stick to save the log to.
Where USB works it does `log save` by itself: to choose the entry is to ask for it, and it says first that the file is not encrypted.

A driver asks the kernel at most four times a second whether the log is on, and formats nothing while it is off. The
hardware log holds commands, state changes, slow requests and errors, not every read, write or report.

Events from warning up have a ring of their own, so many ordinary events never push a crash out.
Each log has a fixed size in memory. In the system log and the hardware log the first quarter is for the first lines, from
the start of the machine, and they stay for good. The rest is a ring: when it is full the oldest lines go, and the reader
is told how many.

### 2. What is never logged

- What a program prints for its user, and what the user types. Only programs that the kernel itself starts as a
  driver or a system service write to the system log. The list of them is in the kernel (`kernel/src/syslog.rs`); a
  program cannot ask to be on it, and the shell, the installer and the unlock screen are not.
- The message of a panic in a program, since it can quote the user's data. The file and line are logged.
- Memory contents, keys, passwords, recovery keys and disk serial numbers.
- What passes through a device: the reports of a keyboard, network traffic, the contents of a disk, the answers of a USB
  device. The hardware log names the request, not the data.
- Half of every network address and all of every USB serial number in what the driver VM's Linux prints: they tell one
  device from all others, and the address of a Wi-Fi base station tells where the machine is.
- Where a program was loaded. A place in its code is an offset in its file, which `addr2line` takes as it is.

### 3. Who may read

Reading needs a `system-info` capability. The shell and the log worker (section 5) have one that answers everything, and
the Event Viewer (section 6) one that answers only the logs. No other app can read any log, not even its own.

### 4. Keeping a log

- `log save` writes all three logs as text to one new file in the partition named `TOREN-LOGS` on a USB stick, with the
  code of the hardware test. Only a person can ask for it, each time: at the shell or in Settings.
- Internal disks cannot be written: the only driver in that chain is the one for USB controllers. On the stick, only the
  partition with that name is opened. If there are two on the sticks in the machine, nothing is written, since it would be
  a guess which one is meant.
- The file is not encrypted, so that any computer can read it, and `log save` says so before it writes.
- One driver has the whole USB controller, so USB keyboards and mice stop for some seconds, and always start again: also
  when the write fails or the stick is pulled out.
- On an installed system a log service will keep the logs in the `logs` volume of ADR-0038. That is a later step.
- A kernel panic cannot use a driver. Its screen stays the report.

### 5. The page in Settings

The Settings app shows whether the hardware log is on, turns it on or off and saves the logs. It must not be able to read
them, to change other settings or to start programs, so it gets one narrow right (the grant `logs`, for this app only) to
ask a log worker for those three things, and to save the two settings of the clock (ADR-0057 point 6). The answers are a
state, the name of the saved file or the number of a reason.

- The worker is the shell without a console, so the file is made by the code of `log save`. It costs no program of its
  own, and runs only while the app is open.
- It can read all logs and change the settings that a shell can. Of the shell's other rights it has one operation of the
  `launcher`: to save a log. It cannot start programs, reach files or turn the computer off.
- The page says before the press that a USB mouse and keyboard stop during a save and that the file is not encrypted.
- What the USB keyboard and mouse held down when their driver ended is released for the desktop. Otherwise the Enter that
  starts a save would stay down for good.

### 6. The Event Viewer

An app in the Apps menu (`apps/event-viewer`, John 2026-12-25) shows the three logs in one list, in the order of time, or a
part of it: the system services, the programs, the kernel or the hardware, and of each of them everything or only crashes
and errors.

- Its right is the grant `log-read`, for this app only: a `system-info` that answers the events, the system log and the
  hardware log, and no other kind. It cannot see what runs now, turn a log on or off, save one or pass the right on.
- The logs tell something about the machine and what is done with it, so the app must not be able to send them anywhere. It
  has no other grant than its window, the theme and language, and the keyboard layout, and the desktop's build refuses
  `log-read` together with `network`.
- Whether a crash was in a system service or in a program is said by the kernel in each event, from the list that also
  decides who writes to the system log (section 2). The app does not guess from names.
- "Programs" holds only crashes: what programs print is still never logged.

## Order

1. Events that say enough about a crash, and the system log.
2. The hardware log, with its boot entry.
3. Saving to a USB stick from a normal boot.
4. The log service, with the `logs` volume.

## Consequences

- A photo of `log` is enough to find the line in the program that crashed.
- The system log is trusted to hold only what drivers and services print, so what they print must follow section 2.
- The system log can hold the machine's network address and the names of its disks and USB devices. Look through it
  before posting it in public.
- A program that another program started is only called `spawned` in the log, since the parent chooses what it runs.
- The kernel grows by 8 KiB for step 1, most of it the code that keeps and cleans the lines and a larger event log.
  The 64 KiB of lines are on the heap.
- The hardware log costs one check per step while it is off. While it is on, an ordinary boot in QEMU writes about 50 lines
  and takes no measurably longer time. Its 128 KiB fit in the kernel's heap as it is. The code for it adds another 8 KiB
  to the kernel.

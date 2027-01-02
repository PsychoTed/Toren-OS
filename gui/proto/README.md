# GUI control protocol

Protocol 2, version 29, with the 16-byte little-endian IPC header. Length counts
bytes after the header. Flags and padding are zero. The first eight payload
bytes carry the connection generation.

| Op | Direction | Name | Fields after generation |
| --- | --- | --- | --- |
| 1 | Client to compositor | Connect | Empty |
| 2 | Compositor to client | Connected | Empty |
| 3 | Compositor to client | Configure | width and height as u32, serial u64, state u32, reserved u32 |
| 4 | Compositor to client | DrawNext | Empty |
| 5 | Compositor to client | Hidden | Empty |
| 6 | Client to compositor | Submit | frame u64, buffer u64, configure serial u64, damage x/y/width/height as four u32, reserved u64 |
| 7 | Compositor to client | Presented | frame u64, monotonic timestamp u64 |
| 8 | Compositor to client | Discarded | frame u64 |
| 9 | Compositor to client | Released | frame u64 |
| 10 | Compositor to client | Input | key u32 (Tab 1, Shift+Tab 2, Enter 3, Space 4), reserved u32 |
| 13 | Compositor to client | ClientBudgetAvailable | Empty |
| 14 | Client to compositor | NextEvent | Empty |
| 15 | Compositor to client | Rejected | reason u64 |
| 16 | Client to compositor | RegisterBuffer | buffer u64 and one memory-object capability in IPC slot zero |
| 17 | Compositor to client | BufferRegistered | buffer u64 |
| 18 | Client to compositor | GetOutput | index u32, reserved u32 |
| 19 | Compositor to client | Output | index u32, reserved u32, ID u64, x/y as two i32, width/height as two u32 |
| 20 | Compositor to client | CloseRequested | serial u64, reserved u64 |
| 21 | Client to compositor | CloseAnswer | serial u64, decision u32 (Close 0, KeepOpen 1, Pending 2), reserved u32 |
| 22 | Compositor to client | SurfaceClosed | Empty |
| 23 | Client to compositor | SetTitle | 0–128 UTF-8 bytes |
| 24 | Compositor to client | TitleSet | Empty |
| 25 | Client to compositor | ReadKey | Empty |
| 26 | Compositor to client | KeyInput | set-1 code u64, pressed u64 (0 or 1) |
| 27 | Client to compositor | WaitEvent | Empty |
| 28 | Client to compositor | SelectPointer | Empty |
| 29 | Compositor to client | Pointer | x/y as two i32, kind u32 (Motion 1, Press 2, Release 3, Wheel 4, Leave 5), argument u32 |
| 30 | Compositor to client | PointerSelected | Empty |
| 31 | Client to compositor | RequestSize | default, minimum and maximum width/height, each as two u32 logical pixels, flags u64 (bit 0: app uses Esc, bit 1: app draws its own title bar) |
| 32 | Client to compositor | RequestState | state u64 (Normal 0, Maximized 1, Fullscreen 2) |
| 33 | Compositor to client | SizeRequested | Empty |
| 34 | Compositor to client | StateRequested | Empty |
| 42 | Client to compositor | SelectActivity | Empty |
| 43 | Compositor to client | Activity | focused u64, minimized u64 (each 0 or 1, never both 1) |
| 45 | Client to compositor | SelectWake | bits u64 (nonzero) and one notification capability in IPC slot zero |
| 46 | Compositor to client | WakeSelected | Empty |
| 48 | Client to compositor | RequestAction | action u64 (Move 0, Minimize 1) |
| 49 | Client to compositor | AskPage | Empty |
| 62 | Client to compositor | SetPointer | shape u64 (Arrow 0, Text 1, Hand 2, Horizontal 3, Vertical 4, Falling 5, Rising 6; protocol 29) |
| 50 | Compositor to client | Page | 16 bytes: the page of the app that the user chose in the Apps menu, lower-case letters and `-`, zero-padded; all zero for none |
| 53 | Client to compositor | AskScreen | Empty (protocol 20) |
| 54 | Compositor to client | Screen | the screen's own width and height as u32, in pixels, not zero; the desktop may be drawn in fewer (protocol 20) |

The codec validates message shape. The future compositor still owns geometry,
validates damage against the registered buffer and associates an endpoint with
the current generation. Peer loss comes from the kernel IPC status. Reconnection is a local
transition after the supervisor supplies a replacement endpoint. Opcodes
11 and 12 are reserved and rejected in both directions.
Version 2 transfers a capability during RegisterBuffer. Submit refers to a
buffer id scoped to its session. All messages except RegisterBuffer and SelectWake (version 14) reject attachments. The
receiver validates that the memory-object capability has only READ and MAP.

Version 3 adds output enumeration. After startup, request indexes from zero.
An all-zero ID, position and size ends the list. Clients and compositors must
use the same protocol version. The list is fixed for the current prototype.
What it needs before screens can come and go is in
[ADR-0031](../../docs/adr/0031-desktop-shell-layout-glass-and-workspaces.md), section 7.

Version 4 adds the close messages, each with 16 bytes of fields following the
common generation word. Configure carries a serial and state (Normal 0,
Maximized 1, Fullscreen 2, Tiled 3, Desktop 4). The startup Configure uses serial zero.
Submit uses zero for a normal frame or the configure serial for an
acknowledgment. A zero-sized damage rectangle requires a nonzero serial.
Only the compositor can decide whether the serial and buffer identify a
pending state-only configure.

Version 5 adds the generic SurfaceClosed event. The compositor returns it
on a delivered Close answer, or on the next event poll after a confirmed
force-close. A lost endpoint signals peer loss to the client locally. Its
former surface has no live endpoint for event delivery.

Each IPC call still needs a transport reply. An ignored CloseAnswer or Submit
with a stale configure serial gets zero bytes and no protocol acknowledgment.
The same empty reply completes a valid Pending or KeepOpen answer. Submit
with zero damage requires a nonzero configure serial and x=y=0.

The native session exposes F9 to select the next window and F10 to request
closing it. A second F10 on an outstanding request, or expiry of the
five-second unanswered request, shows a compositor-owned prompt. Wait (W)
dismisses the prompt while retaining the original serial. Close anyway (C)
only applies to an already visible prompt. A Pending answer stops the timer,
and a subsequent F10 can still raise the prompt immediately. Pending and
KeepOpen leave a visible prompt in place. A new close within five seconds
of an accepted KeepOpen raises the prompt immediately. W and C apply to
the selected window only, even when other windows have open prompts.

F8 requests a resize for the selected window, toggling its size between
192 × 80 and 160 × 64 within the fixed prototype tile. Existing pixels
remain visible until a matching resize frame is accepted and its reply is
delivered. A size change requires a buffer registered for that configure.
The prototype uses tightly packed BGRA rows. A frame that answers a configure
requires full damage; other frames may damage less (version 14). Any area of the tile outside the new rectangle is cleared.
A same-size state change can be acknowledged with canonical zero damage
and a registered buffer from the active size, without reading or displaying
pixels. It returns Released for the serial-bearing Submit and does not
schedule a frame outcome. A stale serial gets an empty transport reply.
A one-second retry queues the same Configure and serial for the next poll.
It does not set the close prompt.

Version 6 adds the non-fatal `Rejected(ResizeDeferred)` reply. It means a
pixel-bearing Submit for the current configure and a matching registration
was deferred by compositor UI. The compositor has not read the pixels,
consumed the frame or draw credit, or acknowledged the serial. The buffer
stays registered under the normal budget policy. The client can retry that
Submit on the next delivery of the same Configure, after draining any
pending frame outcome. A newer Configure supersedes the retry. A state-only
acknowledgment can still complete while the prompt is visible.

The compositor releases buffers registered for a superseded pending size
when that configure is replaced. It releases the old size's registrations
after a size-changing Submit commits. The active size stays registered
while the next size is pending, including same-size state changes. A
buffer retired this way can be registered again for the current size.
UnknownBuffer describes a missing registration for the requested size epoch.

Version 7 adds SetTitle and TitleSet. SetTitle carries exactly the UTF-8
bytes after the generation word. It carries no terminator, padding or
attachments. The toolkit truncates at a character boundary at 128 bytes.
The compositor rejects invalid UTF-8 and titles over 128 bytes as
Malformed. It removes Unicode Cc, Bidi_Control, Zl, Zp, U+200B (ZERO WIDTH
SPACE) and U+FEFF (ZERO WIDTH NO-BREAK SPACE), and preserves ZWJ and ZWNJ.
Title changes are scoped to the live window endpoint and applied
after the reply is delivered. The native prototype paints the title in a
separate compositor-owned strip above the client pixels. Its bitmap font
uses a fallback glyph when a character is unavailable.

## Native IPC demo

Start a dedicated endpoint and both ELF processes from the Toren shell:

```text
pair gui-control gui-control-server gui-control-client
```

The client expects `gui-control: OK`. Connect returns Connected. Two
NextEvent calls receive Configure and DrawNext. Further calls get Rejected
with NoEvent. Rejection codes are Malformed (1), Session (2), NoEvent (3),
PixelTransportUnavailable (4), BufferBudget (5), UnknownBuffer (6), and
ResizeDeferred (7).

The existing shell launcher supplies one dedicated endpoint. The demo uses
fixed 192 × 80, four-byte pixels, at most two registered buffers per client
and 223 total (255 capability slots less 32 reserved for IPC and
other handles). Registrations remain valid while idle. If a budget is full,
a new registration can reclaim the oldest slot unused for at least two
seconds. Per-client pressure only reclaims from that client. UnknownBuffer
can be recovered by registering the buffer again when budget is available. A revoked registration is removed on use and
the receiver removes all session registrations on peer closure. The server
keeps only one temporary read-only mapping and one private row of scratch
space. There is at most one pending frame outcome and it holds no pixels.

The demo checks two submissions from one registration, closing its mapping
before sending Released. On subsequent polls, it reports Discarded because
it has no display backend, then issues one DrawNext according to its own
scheduling policy. The shared session does not schedule frames on release.

For an automated boot test, run `make iso` followed by
`python3 user/check-gui-control.py build/toren-x86_64.iso`. The client checks
the startup exchange, validation, per-client budget, lazy revocation, idle
retention, and reclamation under pressure. Host tests exercise several clients against a shared registry. The
server confirms that it observed peer closure.
The native server keeps startup and frame outcomes per connection. Its
receive loop accepts dedicated endpoints and gives each ready endpoint one
turn per pass until the readiness mask drains.
A disconnected endpoint releases only its own registrations. The existing
`pair` command still starts the server with one endpoint. Host tests exercise
the same request dispatcher with interleaved clients, overlapping buffer and
frame IDs, and a disconnect while another client has an outstanding outcome.

Endpoint loss or a receive capability error disconnects only that client.
Malformed requests receive a rejection. A timed-out reply does not close
the endpoint, since the client may issue more calls. Server-wide resource
or invariant failures are reported separately.

The native server binds endpoint readiness bits to one notification and
waits without a deadline. The boot test also launches two clients with
`session`, waits for both to become idle, and checks that the compositor
remains blocked with zero additional accounted CPU time over at least one
second. This test exercises the headless protocol path.

For the trace build, run `make iso USER_FEATURES=gui-control-server/test-trace`
and pass `--test-trace` to the boot test. It counts returns from the
compositor's blocking wait in addition to CPU milliseconds, then injects a
key and checks that the same notification wakes the server. The standard
build is tested for the absence of both trace messages.

A display session requires a working input capability. A missing
capability or a bind or read failure exits the server with code 2.
On overflow the server clears its key and modifier state and exits with code 2. It drains input readiness
before dispatching frame requests in the same notification pass. Each pass
reads at most 32 input records. A nonempty read schedules another pass on
the same notification, so queued input keeps progressing alongside frames.
Other server failures use code 1. The server attempts to remove the input
binding with zero notification and bits and reports a failed unbind. Process
exit releases the display, revokes its grants and resets the input queue.
The shell's `session` launcher makes one restart attempt on code 2.
The optional `gui-reconnect` startup endpoint accepts an empty call with
zero reply bytes and returns a fresh GUI capability on recovery. Clients
discard the old endpoint and repeat session setup and buffer registration.
Clients may wait on the channel throughout the session. The launcher
applies a single five-second deadline after observing compositor exit and
closes the channel when recovery or the session ends.

The trace build also accepts F11 to inject an overflow and F12 to inject an
input failure for the boot test. That test confirms that another process can
claim the display after the compositor exits. The injection is compiled out of the standard build.

The secure attention filter passes ordinary modifiers, Escape and Delete
to the client input path. It consumes only a chord's completing key and
its repeats and release. On activation it emits releases for keys already
pressed on that path, then replaces all client pixels with a
compositor-owned placeholder.
The placeholder remains active until the compositor exits. A full trusted
view and client input routing are future work.

Version 8 adds ReadKey (25), with the generation word only, and KeyInput
(26), with generation, the set-1 scancode including the bit-8 E0 marker,
and a canonical boolean press flag. Reading opts the endpoint in to a
bounded queue for the selected window. NoEvent means it is empty. Code
zero with a false press flag resets client input after overflow or focus
change. The compositor consumes secure-attention and window-management
keys before delivery. Frames for visible sessions can carry arbitrary
packed BGRX pixels. After opting in, WaitEvent (27) can hold a single
reply per connection until a keyboard or window event is available. Callers
provide a reply buffer of at least MAX_ENCODED bytes. It uses the same
generation-only payload as ReadKey. Ordinary NextEvent remains nonblocking.

Version 9 adds pointer input. A client that can decode it sends
SelectPointer (28) once and gets PointerSelected (30). Before that, and
for any client that never selects it, no Pointer event is queued, so older
clients that reject unknown events keep working. Pointer (29) shares the
input queue with KeyInput, in arrival order, and is read with ReadKey or
WaitEvent. Its x and y are surface pixels, signed. The argument is the
button for Press and Release (Left 0, Right 1, Middle 2), the signed number
of steps for Wheel (positive away from the user, never zero), and zero for
Motion and Leave. Leave also has x = y = 0. Each event has one encoding;
anything else is rejected.

Only the focused window hears the pointer, and only over its content, not
the compositor's title bar, desktop components or open menu. A button
pressed there grabs the pointer for that window until every button it saw
is released, so motion and the release reach it even outside the window
(coordinates can then be negative or past the edge). When the grab ends
outside, or the pointer moves off the content, the window gets Leave.
Leave means every pointer button counts as released. A focus change or
queue overflow sends the key reset (code zero) followed by Leave if the
pointer was inside. A run of queued Motion keeps only the newest position.

Version 10 adds the window size rules of ADR-0033 section 8. RequestSize
(31) is the app's wish in logical pixels: a default size, a minimum and a
maximum (a maximum side of zero means none), and whether the app uses Esc
itself, so Esc does not leave fullscreen (F11 always does). Every side is
at most 16384, the minimum is nonzero and at most the default, and a
maximum is at least the default; the flags word is 0 to 3 (0 or 1 before version 22). It may be sent
right after Connected, before the first NextEvent, so the first Configure
already has the right size, and again later. The compositor answers
SizeRequested (33), clamps the wish to the limits and the work area, and
multiplies by the output scale; the size itself arrives in a Configure.
Once the user has resized a window, a later wish does not move it.
RequestState (32) asks for Normal, Maximized or Fullscreen (never Tiled or
Desktop, which are the compositor's layout) on a configured window. StateRequested
(34) means a Configure with the new state follows; Rejected with
NotAllowed (8) means the state is not allowed now, for example fullscreen
without a user action. The current compositor records the wish and grants
only Normal until per-window extents land.

Version 16 adds RequestAction (48), for windows with a title bar of their
own (ADR-0024 section 5). It has the replies of RequestState, and both
actions need a press in the window within the last second. A Move also needs
the left button to be held still; the window then follows the pointer until
that is released, and the app hears that the pointer left. StateRequested
means that the rules allow it. The compositor may still do nothing, for
example with a maximized window that is to be moved, or one with an open
dialog that is to be minimized.

Version 29 adds SetPointer (62): what the pointer looks like over the window's
content from then on. StateRequested answers it. The shapes are the
compositor's own: an app cannot send a picture or hide the pointer, and
what it names is drawn only while the pointer is over the content of its own
focused window, never over a frame, the dock, a menu or a dialog of Toren
(ADR-0043).

Version 22 adds bit 1 of RequestSize's flags: the app draws its title bar
itself (ADR-0070), so its window has none of the compositor's. The app moves
and minimizes it with RequestAction, maximizes it with RequestState and
closes it by closing its session. The bit counts until the window opens; an
open window keeps the title bar it has. The system's dialogs always have the
compositor's.

Version 11 adds the output scale to Configure (ADR-0033 section 8).

Version 12 adds file picks (ADR-0037). The app never names a path; the
trusted `powerbox` service draws the dialog and the app gets a capability
for exactly the chosen object.

| Op | Direction | Name | Fields after generation |
| --- | --- | --- | --- |
| 35 | Client to compositor | OpenFile | flags u64, lengths u64, then the texts |
| 36 | Client to compositor | SaveFile | as 35 |
| 37 | Client to compositor | OpenFolder | as 35 |
| 38 | Client to compositor | RecentFiles | as 35 |
| 44 | Client to compositor | AppData | as 35 (protocol 13) |
| 47 | Client to compositor | Home | as 35 (protocol 15) |
| 51 | Client to compositor | OpenInApp | as 35, read only, name = the path below the home, at most 319 bytes (protocol 18), or from the root with a `/` in front (protocol 19) |
| 52 | Client to compositor | System | as 35 (protocol 19) |
| 55 | Client to compositor | StartFile | as 51 (protocol 21) |
| 56 | Client to compositor | OpenWith | as 51 (protocol 23) |
| 57 | Client to compositor | ShowFolder | as 35, name = a folder in Downloads (protocol 24), or Files' path below the home, at most 319 bytes (protocol 26) |
| 58 | Client to compositor | ShowRights | as 35, no name (protocol 25) |
| 59 | Client to compositor | StartProgram | as 35, name = a program's id, 1 to 255 bytes (protocol 27) |
| 60 | Client to compositor | ChooseProgram | as 35, no name (protocol 27) |
| 39 | Compositor to client | PickStarted | serial u64 (nonzero) |
| 40 | Compositor to client | FileChosen | serial u64, kind u32 (File 0, Folder 1, Shortcut 2), name length u32, then the name; one capability in IPC slot zero |
| 41 | Compositor to client | PickEnded | serial u64, reason u64 (Done 0, Cancelled 1, NotAllowed 2, Unavailable 3) |

Flags: bit 0 read-write, bit 1 multiple; other bits are zero. The lengths
word holds three 16-bit lengths (suggested name, filter label, extension
list) and zero in the top 16 bits; the texts follow in that order and fill
the payload exactly. Names are 1–255 bytes of UTF-8 without `/` or NUL and
not `.` or `..`. The extension list is 1–8 extensions of 1–16 of `a-z`,
`0-9`, separated by single spaces, at most 64 bytes; the label is at most
64 bytes without control characters, and the two are both empty or both
set. Per op: OpenFile names no file; SaveFile is always read-write, never
multiple, and the name is a suggestion or empty; OpenFolder,
RecentFiles and System carry no texts and are never multiple; RecentFiles
and System are read-only; AppData and Home carry no texts, are read-write and never
multiple. In the compositor's job for the powerbox the name of a Home is
the place the user chose in the Apps menu; an app's own is ignored.
Anything else is rejected.

The compositor answers PickStarted, or Rejected with NotAllowed (8: the
app's manifest has no `files` grant, or no `files-rw` for a read-write
open or a folder, or the window had no key or button press in the last
second; RecentFiles shows no dialog and needs no input; AppData needs no
grant and no input, only a window the launcher started for an app; Home
and System need the `home` grant and no input),
PickerBusy (9:
the window has a pick open) or Unavailable (10: the file dialog service
does not run). A started pick sends zero or more FileChosen, then one
PickEnded, as events on the window's session. FileChosen is the only event
with an attachment: `CompositorMessage::write_with_handle` and
`read_with_attachment` carry it, `write_ipc` and `read_ipc` reject it.
Closing the window ends its pick. The largest message, a pick request,
sets `MAX_ENCODED`.

AppData (op 44, GUI-115) asks for the app's own data folder: the powerbox
makes `/user/apps/<manifest id>/data` if needed (ADR-0038 section 5 moves
it to `/home/<user>/apps/<id>/data` with the per-user homes) and answers
one FileChosen folder, read-write, named `data`, without a dialog. The
grant ends with the app like any other. The file dialog never lists
`/user/apps` and never grants it, a folder inside it or a folder that
contains it (`/user`, `/`).

Home (op 47, version 15, ADR-0045) asks for the user's whole home folder,
without a dialog. The manifest must have the grant `home`, which the build
gives to the bundled Files app alone. The answer is one FileChosen folder,
read-write, or read-only if the user turned changing off on the app's
Permissions page, or PickEnded NotAllowed if the user turned the access
off. Its name is that place (`documents`), or `home`. The folder never shows or reaches the settings and `/user/apps`.

System (op 52, version 19, ADR-0045 section 10) asks for the root folder
of the volume, read-only, under the same grant and the same switch as Home.
What is left out of Home is left out here too, as are the powerbox's own
records and saved passwords.

StartFile (op 55, version 21, ADR-0045 section 8) asks to start the program in a
file. The powerbox asks the user first. The answer is `StateRequested` or a
rejection, and the app hears nothing more: the desktop tells the user how it went.

OpenWith (op 56, version 23, ADR-0045 section 7) is OpenInApp after a choice: the desktop
asks the user which app opens the file, and remembers it for that type. The answer is
the same, and the app that asked does not get to know what the user chose.

ShowFolder (op 57, version 24, ADR-0065) is for installed Linux apps alone, when the user
clicks "show in folder": Files opens with the app's own folder in Downloads. It needs a key or a
button press in the last second, and one press opens one folder. The name can only be that of a
folder in Downloads, and the app gets nothing of what Files shows.

Version 26 (ADR-0081) adds the window state Desktop: the window is the desktop itself, below all others and without a
frame. The first Configure carries it, and no client can ask for it. In this state alone the fourth byte of a pixel
counts: it says how much the pixel covers, 0 to 255, and the colours are premultiplied with it. An app that has the
home, which is Files, may give ShowFolder a path below the home. The name of a Home and of the folder that answers it can
be such a path too, with the place in front (`home:Desktop/Letters`).

ShowRights (op 58, version 25, ADR-0065) is for Toren's Settings app alone: the powerbox opens the
list of what every app may do. The same rule about a key or a button press holds, and Settings
neither sees the list nor hears what the user changes there.

StartProgram and ChooseProgram (ops 59 and 60, version 27, ADR-0082) are for Files alone, and need a key or a button
press in the last second. The first starts the program that a shortcut has. The second has the user choose a program in the
Apps menu, for a new shortcut. The answer is `StateRequested` or a rejection. The shortcut comes to the desktop's own window
as a FileChosen of the kind Shortcut, with the program's name and a memory object to read, which holds what
`shortcut.rs` says. No PickEnded follows, and one also comes when the user makes a shortcut in the menu.

Clip (op 61, version 28, ADR-0084) is for Files alone: the path of what the user has cut or copied, with `write` if it was
cut, after a key or a button press in the last second. Without a name there is nothing any more, which needs no press. Every
other window of Files gets it as a FileChosen of the kind Clip with a memory object to read, which holds what `clip.rs`
says. No PickEnded follows.

The texts are not part of the decoded enums: `ClientEvent::Pick` holds the
kind and flags, `CompositorEvent::FileChosen` the serial and kind. The
texts stay in the message buffer (`PickTexts::of`, `pick::chosen_name`),
and `ClientMessage::encode_pick` / `CompositorMessage::encode_chosen`
write them. The enums are copied through the compositor's call chain on
its 16 KiB stack; inline names made them 270-400 bytes and overflowed it.

Version 14 lets a frame name only what changed, and an app sleep until its
window has an event.

Submit's damage may be any nonempty rectangle inside the window when the
configure serial is zero. The buffer still holds the whole frame: damage is
what changed since the previous Submit on the connection. The compositor
copies at least the damaged pixels into private memory and shows them. It
copies the whole window when it does not have the previous frame: the first
frame, one after a Discarded frame, or one after a size change. A rectangle
that reaches outside the window is Malformed.

SelectWake (45) carries a notification with exactly the SEND right. The
compositor raises `bits` in it when an event waits for NextEvent or ReadKey,
once until the app's next request, so an app can sleep on one notification
for its window and its own sources. Raising never blocks, so a stuck app
cannot hold the compositor up. A second SelectWake replaces the first; a
notification that can no longer be raised is dropped. Another capability is
Malformed. An app should still wake now and then: the notification says
nothing when the compositor itself is gone.

### The powerbox link (protocol 7 version 6, ADR-0037 steps 4 and 4b)

The compositor's private link to the `powerbox`, the trusted file dialog
(`gui/proto/src/powerbox.rs`); no app speaks it. The kernel gives the
compositor the receive side (`powerbox`) and the powerbox the send side
(`compositor`). The powerbox calls, the compositor answers:

| Op | Direction | Name | Payload |
|----|-----------|------|---------|
| 1 | Powerbox to compositor | NEXT | empty; held until there is a job or a page |
| 2 | Powerbox to compositor | CHOSEN | serial u64, kind u64 (File 0, Folder 1), name; one capability (the granted object) |
| 3 | Powerbox to compositor | END | serial u64, reason u64 (as PickEnded) |
| 4 | Powerbox to compositor | WAIT_GONE | empty; held until an app exits (the powerbox's exit thread, so revocation never waits behind a dialog) |
| 5 | Powerbox to compositor | RIGHTS | the id of an app (ADR-0065): what may it do? One of Toren's own that asks for neither the internet nor sound is not known |
| 6 | Powerbox to compositor | SET_RIGHTS | what it may do from now on (u8), with 8 if the user has said whether it may reach the home network, then its id; OK or FAILED Busy |
| 7 | Powerbox to compositor | APP | index u64: one app of the list, from 0 |
| 10 | Compositor to powerbox | JOB | serial u64, app u64, flags u64 (bits 0-31 the pick op 35-38, bit 32 read-write, bit 33 multiple), lengths u64 (bits 0-15 name, 16-31 label, 32-47 filter, 48-55 app ID, 56-63 app label), grants u64 (the app's grant bits), then the texts: name, label, filter as in ops 35-38, the manifest app ID (at most 24 bytes) and its menu label in the desktop's language (at most 64); one capability: a new window endpoint (send and grant) for the dialog, none for RECENT_FILES, which the powerbox answers without a dialog |
| 11 | Compositor to powerbox | APP_GONE | app u64: an app that exited; the powerbox removes its grants (only as the answer to WAIT_GONE) |
| 12 | Compositor to powerbox | PAGE | grants u64, lengths u64 (bits 0-7 app ID, 8-15 app label), then the two texts; one capability: a new trusted window endpoint for the app's Permissions page |
| 13 | Compositor to powerbox | ASK_HOME | as PAGE, for an installed app that tries to reach the home network: the window asks the user, and the answer comes as SET_RIGHTS |
| 14 | Compositor to powerbox | LIST | empty; one capability: a new trusted window endpoint for the list of all apps |
| 22 | Compositor to powerbox | RIGHTS | two u64: what the app asks for, and what it may do of that (internet 1, home network 2, sound 4), with 8 if the user has said whether it may have the 2. An app that is not known: FAILED Unknown |
| 23 | Compositor to powerbox | APP | what the app asks for and what it may do of that, as RIGHTS (one u64 each), then the app as in PAGE. After the last app: FAILED Unknown |
| 20 | Compositor to powerbox | OK | empty |
| 21 | Compositor to powerbox | FAILED | u64: Unknown 1 (no such open pick), Busy 2 (a FileChosen for it is already queued), Malformed 3 |

The first call marks the powerbox as connected; before that, and after its
link dies, an allowed pick answers Unavailable (open picks end with
PickEnded Unavailable). The compositor creates the dialog's window
endpoint itself and keeps only its receive side, so the window closes when
the powerbox drops it. That window is trusted: its title bar keeps the
trusted colours with an accent bar at its left, which no app can draw; it
opens centred over the app's window, takes the focus, and is modal for it
(focusing the app's window focuses the dialog). A pick that ends on the
compositor's side (the app's window closed) takes the dialog window away;
the powerbox sees it close and answers END Cancelled, which then gets
FAILED Unknown. The results go to the app's window as FileChosen and
PickEnded; while results of a pick wait unread, the window cannot start
another (PickerBusy). One FileChosen per pick for now (`multiple` opens
deliver the first file); RECENT_FILES delivers up to eight.

A Permissions page opens from the padlock button in an app window's title
bar (modal over that window, like a dialog), or from the list of all apps
(LIST), which Settings > App permissions in the Apps menu opens on its own.
The list asks for its apps with APP: Toren's own first, then each installed
program once, however many entries it has in the menu. The page then takes
the place of the list in the same window. The compositor queues at most
four windows, one per app and one for the list, and sends the next with NEXT once no dialog is
waiting for a window; the terminal has no page. That of an installed app has
grants 0 and is sent when the compositor knows the app's rights.

Version 13 adds window activity (GUI-112). After `SelectActivity` the
compositor answers with the window's current `Activity` and from then on
reports every change of focus (keys go to this window) or minimize from
`NextEvent` and `WaitEvent`, one event per change it sees between passes,
so only the latest state counts. A minimized window is never focused. Focus
loss still also queues the key reset (code 0) and a pointer Leave, in the
input queue; the toolkit releases the app's held keys on either. Clients
that never send `SelectActivity` see no new event.

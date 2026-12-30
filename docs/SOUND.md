# Sound

How a program's sound gets to the loudspeakers (ADR-0071). Read [DRIVER_VM.md](DRIVER_VM.md), "Sound", for the Linux guest that
has the sound controller, and for what was measured.

**Today:** the images have the guest, the volume is set in the panel or with `sound`, and the app Music plays WAV and MP3 files. A computer whose sound controller
cannot be lent is silent, and says so. Linux programs have sound: Firefox played music on a real computer on 2026-12-30. Windows programs have it through Wine, tried in QEMU only.

```text
program --+                                      +-- vm-host -- sound guest (Linux) -- controller
program --+-- sound-service (mixer, volume) ---+
      `sound`                      `sound-link`  +-- USB sound, later
```

* **`sound-service`** adds up what the programs play and sets the volume. It has no device, no files, no network and no heap. It can read the settings, not change them.
* **The kernel** starts it, and the guest with it, when there is a sound controller that can be lent. Each is started again when it ends, three
  times a boot. A program that plays meanwhile waits: its capability stays valid, but it has to open its stream again if the service ended, and
  nobody hears it until the user allows it sound anew or opens it again: the new service does not know what the user has chosen ([ADR-0065](adr/0065-an-app-library-with-flathub.md#what-an-app-may-do)).
* **Both are urgent threads** for the scheduler ([ARCHITECTURE.md](ARCHITECTURE.md)), with a limit.

## The sound

48000 frames a second, a signed 16-bit sample for the left and one for the right. A program with another rate converts it itself.

Each side of a stream owns one shared object that only it can write (`user/sound-ring.rs`): the program its sound and a count, the service how much it
has taken. Neither can crash the other, and everything that comes from the other side is checked. A program may be at most 8192 frames ahead, 171 ms.

**The controller is the clock.** Every 10 ms the guest reports a period played, `vm-host` takes the next one, and the service mixes another. Nothing
is timed by the processor's clock. From the mixer to the loudspeaker there are at most two periods with the service, one in `vm-host` and three with the guest,
so about 60 ms. That is good for music and video, and too much for playing an instrument.

**When nothing plays** for five seconds, the controller is stopped, and nobody wakes up any more.

## The volume

0 to 100, and off. It is set in the mixer, so that it works the same with every controller. The loudness goes with the third power, as the ear hears it: 50 is 18 dB
below 100. A change goes over 5 ms, so that it does not click.

It is remembered over a restart, as `sound.volume` and `sound.muted` in the settings: the shell and the panel, which change it, save it, and the service only reads it when
it starts. The first time it is 60. `settings set sound.volume` alone changes what the next start has.

`sound` in the shell shows it, `sound 40`, `sound off` and `sound on` set it, and `sound test` plays 440 Hz at the left and 660 Hz at the right.

**Only the analogue outputs work,** headphones and loudspeakers, all at once. Sound over HDMI and DisplayPort needs the driver of the graphics card ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md#9-sound-two-ways-in-one-service)),
and is not there yet. The panel and `hwinfo` say so.

On the desktop, the loudspeaker in the tray opens a panel with a slider and a switch (`volume_view.rs` in `user/gui-control-server`). The wheel and the
arrow keys change the volume by 5, Enter turns sound off and on, Esc closes. A cross at the loudspeaker means off, a question mark that there is no sound. The
panel asks the service every five seconds, so it also shows what the shell has set. Only the desktop draws it, as with Wi-Fi.

## Who may do what

The capability `sound` has a badge that says what its holder may do (`user/sound-protocol.rs`): play, set the volume, or everything (badge 0). The shell and the
desktop have everything. An app whose manifest asks for `sound` may play, and not set the volume. A program with a badge has at most four streams of the sixteen.

`PLAYER` makes a capability that may only play, for a program that the caller starts. The shell uses it for Linux programs.
`SILENCE` takes the badge of such a capability, or of an app that the kernel started (the session launcher tells it), and from then on nobody hears what it plays, until it is undone. Its sound still goes by the clock, so a video goes on. Only the
system (badge 0) may ask for it: it is the switch for sound on an app's Permissions page ([ADR-0065](adr/0065-an-app-library-with-flathub.md#what-an-app-may-do)).

Nothing in Toren records sound, and the service has no way to ask for it.

## For programs

The crate `user/toren-sound`: `Stream::open`, `write`, `wait` and `end`, and `volume` and `set_volume`. It needs no heap. `user/shell/src/target/sound.rs`
shows how it is used, and `apps/music-player/src/deck.rs` how a thread of its own keeps the service supplied while the window does something else.

The crate `user/toren-audio` reads WAV files (8, 16, 24 and 32 bits, floating point, mono and stereo) and MP3 files, from 8 to 384 kHz, and gives sound as the service wants it.
It has no unsafe code and keeps only a small part of the file in memory. MP3 is decoded by `nanomp3-core`. What it does with a 125 second song, at 48 and at 44.1 kHz, agrees with
ffmpeg to the rounding of a 16-bit sample. A file at 48 kHz with 16 bits goes through unchanged.

## Linux and Windows programs

Most programs for Linux can play through PulseAudio's library. Wine does, and for programs that use ALSA the Flatpak runtimes have a plugin that does.
Toren answers as PulseAudio's server, with a library of its own (`linux/pulse`, crate `toren-pulse`), written from the protocol as programs use it and compared with
a real server in its tests. None of PulseAudio's code is in it.

```text
Linux program --+
Linux program --+-- the service that they share: linux/pulse --(one stream)-- sound-service
           /run/flatpak/pulse/native
```

* The server runs in a thread of the service that the programs of one command or app share (`user/linux-runtime/src/target/sound.rs`), as the window server does.
  The programs find it by `PULSE_SERVER`, and get no capability for it. They hear nothing of other apps, and cannot see that there are any.
* It converts what they play to 48 kHz stereo, with whole numbers only: 8, 16, 24 and 32 bits, floating point, one to eight channels, up to 384 kHz. Noise from another rate is 75 dB below.
* All streams of a command are one stream for Toren, which is there only while something plays. It is kept 60 ms ahead. With the 60 ms from there to the loudspeakers, which programs
  are told, a video can keep its picture in step.
* A program can set the volume of its own streams, not of the computer.
* Without anything to play on, sound goes by the clock and is lost, so that a video goes on.
* A `linux` command and a program that is started from Files can play. An installed app can if it says so (`sockets=pulseaudio`), as on Linux, and the user has not switched it off. Without the right, or without a sound service, there is no server.

What a program finds missing: recording (there is no microphone, and no "monitor" of what others play), shared memory, compressed formats, choosing between loudspeakers, and PipeWire's
and ALSA's own ways to the hardware.

## Tests

`cargo test --manifest-path linux/pulse/Cargo.toml` asks this server and a real PulseAudio the same things, and has `paplay`, `aplay` and GStreamer play through it. It needs the packages
`pulseaudio pulseaudio-utils alsa-utils libasound2-plugins gstreamer1.0-tools gstreamer1.0-pulseaudio gstreamer1.0-plugins-good`.


```text
cargo test --locked --manifest-path user/Cargo.toml -p sound-service -p vm-host -p toren-audio
```

In QEMU without hardware help, programs that need many system calls for each piece of sound (mpv, Wine) play with gaps, because the emulated computer is too slow. `-icount shift=0,sleep=off`
gives a fair clock instead, but it does not work with every program: QEMU 8.2 can then deliver an interrupt twice to the sound guest after one injection, the second time while the guest has
interrupts off. The guest hangs and nothing plays. QEMU's log (`-d in_asm,int`) shows the two deliveries without a VM exit between them.

`make test-sound-panel` uses the panel with the pointer and the keys, with `SCREENSHOTS=<directory>` for pictures. `make test-driver-vm-sound` plays through all of it in QEMU (`driver-vm-sound-play-iommu-intel`, and `driver-vm-sound-linux-iommu-intel` with `paplay` in three apps: one that may play, one that does not ask, and one that the user has refused it) and listens to the recording. `apps/check-music-player.py` plays files in Music on an ordinary image and listens in the same way.

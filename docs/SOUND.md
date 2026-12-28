# Sound

How a program's sound gets to the loudspeakers (ADR-0071). Read [DRIVER_VM.md](DRIVER_VM.md), "Sound", for the Linux guest that
has the sound controller, and for what was measured.

**Today:** the images have the guest, the volume is set in the panel or with `sound`, and the app Music plays WAV and MP3 files. A computer whose sound controller
cannot be lent is silent, and says so. Linux and Windows programs have no sound yet.

```text
program --+                                      +-- vm-host -- sound guest (Linux) -- controller
program --+-- sound-service (mixer, volume) ---+
      `sound`                      `sound-link`  +-- USB sound, later
```

* **`sound-service`** adds up what the programs play and sets the volume. It has no device, no files, no network and no heap. It can read the settings, not change them.
* **The kernel** starts it, and the guest with it, when there is a sound controller that can be lent. Each is started again when it ends, three
  times a boot. A program that plays meanwhile waits: its capability stays valid, but it has to open its stream again if the service ended.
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

On the desktop, the loudspeaker in the tray opens a panel with a slider and a switch (`volume_view.rs` in `user/gui-control-server`). The wheel and the
arrow keys change the volume by 5, Enter turns sound off and on, Esc closes. A cross at the loudspeaker means off, a question mark that there is no sound. The
panel asks the service every five seconds, so it also shows what the shell has set. Only the desktop draws it, as with Wi-Fi.

## Who may do what

The capability `sound` has a badge that says what its holder may do (`user/sound-protocol.rs`): play, set the volume, or everything (badge 0). The shell and the
desktop have everything. An app whose manifest asks for `sound` may play, and not set the volume. A program with a badge has at most four streams of the sixteen.

Nothing in Toren records sound, and the service has no way to ask for it.

## For programs

The crate `user/toren-sound`: `Stream::open`, `write`, `wait` and `end`, and `volume` and `set_volume`. It needs no heap. `user/shell/src/target/sound.rs`
shows how it is used, and `apps/music-player/src/deck.rs` how a thread of its own keeps the service supplied while the window does something else.

The crate `user/toren-audio` reads WAV files (8, 16, 24 and 32 bits, floating point, mono and stereo) and MP3 files, from 8 to 384 kHz, and gives sound as the service wants it.
It has no unsafe code and keeps only a small part of the file in memory. MP3 is decoded by `nanomp3-core`. What it does with a 125 second song, at 48 and at 44.1 kHz, agrees with
ffmpeg to the rounding of a 16-bit sample. A file at 48 kHz with 16 bits goes through unchanged.

## Tests

```text
cargo test --locked --manifest-path user/Cargo.toml -p sound-service -p vm-host -p toren-audio
```

`make test-sound-panel` uses the panel with the pointer and the keys, with `SCREENSHOTS=<directory>` for pictures. `make test-driver-vm-sound` plays through all of it in QEMU (`driver-vm-sound-play-iommu-intel`) and listens to the recording. `apps/check-music-player.py` plays files in Music on an ordinary image and listens in the same way.

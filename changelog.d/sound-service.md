### A sound service with volume (no image has the sound guest yet)
- `sound-service` mixes what several programs play, sets the volume and gives the result to the sound guest, which rests when nothing plays (docs/SOUND.md, ADR-0071).
- `sound` in the shell shows and sets the volume, turns sound off and on, and plays a tone. In QEMU the tone comes out right, through all of it.
- `toren-sound`: a library for programs that play.
- The kernel's code for starting services again is shared, which keeps it at 748 KiB with all of this.

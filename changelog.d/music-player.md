### Toren plays sound: the images have the sound guest, and there is an app for music (ABI `app-sound`)
- The ordinary image has the Linux guest for sound (`driver-vm-6.18.70-9`), so a computer with a built-in HD Audio controller behind an IOMMU plays sound without anything being set (docs/SOUND.md).
- **Music** plays WAV and MP3 files, picked in the system's dialog or opened in Files: play, pause, and go anywhere with the bar or the arrow keys. It has no network and sees no other file.
- A new grant for apps, `sound`: to play, and not to set the volume.
- `toren-audio`: a library that reads WAV and MP3 files and changes their rate to 48 kHz. Music is built with SSE (ADR-0060), without which decoding MP3 took 40 times as long.

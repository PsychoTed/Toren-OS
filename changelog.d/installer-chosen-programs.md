### Programs chosen in the installer say that they are coming, and a faster installation

- Programs that were chosen when Toren was installed are in the Apps menu from the start, with "(being fetched)" after the name; a click
  opens the app library, which shows how far they are. The last page of the installer tells about it.
- The package service fetches the list of apps first, so that the library is not empty while the programs come, and then the web browser
  before Proton. An app that the user installs or removes meanwhile goes first. Without a network it tries again every 15 seconds.
- The library's "Installed" shows them too until they are here: being fetched, waiting, or why they did not come and that it is tried again
  (`waits` in `toren_shelf`).
- The package service read what was chosen once, when it started. If that failed (no clock yet, the folder in use), it said nothing and
  forgot them until the next start. It now tries every 2 seconds, and the library says what is wrong.
- The library no longer says that nothing is installed before it knows, and its line at the bottom no longer names the wrong app when the
  service went on with another one after the user stopped theirs.
- Wine, nearly all of an installation's time, is installed in half the time: the installer encrypts with the processor's AES
  instructions (ADR-0060), and gives the file system 128 KiB at a time instead of 4 KiB, each of which made it encrypt a whole chunk anew.
- The package service does the latter too, through shared memory, so apps from the library are faster to install.
- TFS counts once per change what is not written yet (`Tree::pending`), and not four times: many small files at once are faster.
- Library protocol 2 (`gives_way`) and protocol 17 of the list of installed apps (`waits`).

### Programs chosen in the installer say that they are coming, and a faster installation

- Programs that were chosen when Toren was installed are in the Apps menu from the start, with "(being fetched)" after the name; a click
  opens the app library, which shows how far they are. The last page of the installer tells about it.
- The package service fetches the list of apps first, so that the library is not empty while the programs come, and then the web browser
  before Proton. An app that the user installs or removes meanwhile goes first. Without a network it tries again every 15 seconds.
- Wine, nearly all of an installation's time, is installed in half the time: the installer encrypts with the processor's AES
  instructions (ADR-0060), and gives the file system 128 KiB at a time instead of 4 KiB, each of which made it encrypt a whole chunk anew.
- The package service does the latter too, through shared memory, so apps from the library are faster to install.
- TFS counts once per change what is not written yet (`Tree::pending`), and not four times: many small files at once are faster.
- Library protocol 2 (`gives_way`) and protocol 17 of the list of installed apps (`waits`).

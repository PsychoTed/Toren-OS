### App library

- New shell command `apps`: finds, installs, lists and removes Linux apps from Flathub (ADR-0065). It says whether Flathub has confirmed who publishes an app and whether anybody still looks after it, and hides nothing. Starting an installed app comes in the next step.
- New program `packages`, which does the work and can reach only the internet and the folder `/apps`. An app is there whole or not at all, also when the power goes.
- `toren-web`: `Server` fetches several files over one connection and hands them out as they come.
- `tfs-server`: only one program at a time gets the folder `/apps` (`ERR_BUSY`).
- Fixed in `tfs-server`: it forgot a folder that a Linux program had looked up long ago, also when the program kept using it. The first try with an app of more than 4,000 files ended with "no such file or directory".

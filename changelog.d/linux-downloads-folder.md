### Firefox's downloads are in Files in every language

Toren gives an app that asks for Downloads a folder there, but did not say so where programs look (`~/.config/user-dirs.dirs`). Firefox then used `~/Downloads` in
English only. In Swedish it made a folder "Hämtade filer" among its own data, so the files were nowhere to be seen, and "Show in folder" did nothing. The file is written now,
also for apps that are already installed. What was downloaded before stays among the app's own data, so it has to be downloaded again.

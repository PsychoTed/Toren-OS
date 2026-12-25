### Files: the logo and the wallpaper are files to look at

- `/system/assets` holds `logo.png` and `wallpaper.png`, in Files under System and in the shell. They are shown by the file service and are not on the disk: the wallpaper is the running system's boot module, which the kernel now also gives to `tfs-server`. Nobody can change them there. A start without a desktop has only the logo.

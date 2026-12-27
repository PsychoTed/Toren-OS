### Wi-Fi from the desktop

- A click on the network icon in the desktop's tray opens a panel with the Wi-Fi networks in reach. Pick one, type its password
  there, and say if Toren is to remember it. Remembered and open networks need one click. The panel also searches again and
  disconnects. The icon shows whether there is a network. Hidden networks, and forgetting one, still need `wifi` in a terminal.
- The compositor draws the panel and takes its keys, so no program can read the password. For this it has the endpoint `wifi`,
  as the shell does (ABI `desktop-wifi`).

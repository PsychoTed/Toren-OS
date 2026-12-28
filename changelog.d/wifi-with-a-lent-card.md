### Fixed
- With a network card lent to Linux from the start, the desktop's Wi-Fi panel said "The Wi-Fi service does not answer", `wifi --scan` found
  nothing, and `wifi NAME` answered with the state from before instead of "Connected". The Wi-Fi part of `vm-host` was not
  told that Linux runs.

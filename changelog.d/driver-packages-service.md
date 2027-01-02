### Drivers that are fetched after the installation

- When a device needs a driver that is too large to come with Toren, Toren now fetches it from its own page on GitHub, checks it against the list that is signed with the system, and starts
  it. The first one is for NVIDIA's GTX 16 and RTX 20 cards in computers whose screen is on another graphics unit. It has not been tried on a real card yet (ADR-0071).
- **You decide.** The installer has a ticked box for it when a device needs one, and Settings has the new page Drivers with a switch, how far it is, and why if it does not work. A computer that
  was installed before is told on the desktop before anything is fetched, and where to turn it off.
- The installer and `hwinfo` say of a device that its driver is fetched later.
- If the computer stops while such a driver is being started, Toren does not start it again by itself.

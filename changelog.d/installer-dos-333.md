### A USB disk opens with its password on computers with less memory (DOS-333)

- Checking a password costs memory, up to 1 GiB, and the installer chose as much as its own computer could spare. A USB disk
  or stick made on a computer with much memory then refused the right password on one with little. Such disks now get at most
  256 MiB, which opens where about 600 MiB is free. Disks inside the computer are as before.
- A disk made before keeps its cost. Installing anew changes it, and the recovery key opens it anywhere.

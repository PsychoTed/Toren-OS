### AHCI: disks on ports past CAP.NP

- `ahci-driver` used only ports below the controller's port count (`CAP.NP`), but the implemented-ports register may be sparse beyond it. On an X570 board (AMD 1022:7901, NP 4 with PI 0x33 and NP 2 with PI 0x0c) four SATA disks were never seen, and on the ASUS VM65 (NP 2, PI 0x6) port 2 was skipped. PI is now used as Linux does, and ignored only when it names more ports than NP (DOS-216).

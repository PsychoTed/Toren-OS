### Fixed: keys of removed volumes filled the key table (TFS-024)

- TFS: the keys of removed volumes, and a key left behind when the power goes while a volume is made, are
  removed when the key table is full or the disk is re-encrypted (TFS-024). Before, they stayed for ever, and
  after enough volumes no new one could be made. A key goes only when nothing on the disk refers to it.

### One bad sector no longer takes the whole disk

- A disk that cannot read a sector, and says so, is not stopped for it any longer (DOS-360). Only the file that the sector belongs to
  is lost. Before, every request after it was refused until the next start, also when only the read ahead had wanted the sector.
- The disk is still stopped after 32 such reads in a row, and at once when a write fails or the device does not answer.

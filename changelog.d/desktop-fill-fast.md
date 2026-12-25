### Desktop: windows draw faster on screens with a scale

- At a scale other than 100 %, the compositor filled the whole changed part of a window with the background colour before it drew the window over it. Now it fills only the edge that a fractional scale leaves open.
- A single pixel is written with one store instead of a call to `memcpy`, and a filled row with plain stores. The machine code of the old fill takes 30 ns a pixel on a desktop processor, the new one 0.5 ns.

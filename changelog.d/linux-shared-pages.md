### Files that Linux programs map and share

- Linux programs can share the pages of a file (`MAP_SHARED`), as Wine's programs do to talk to each other. What one stores there is seen by the others and by everybody who reads the file (ADR-0052).
- A program can map a part of a memory object, and 128 objects instead of 16 (`mem_map_object`, ABI 0.61).

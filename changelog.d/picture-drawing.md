### Pictures show at once, and a double click counts after a change of window

- Apps draw pictures with whole numbers instead of floating point, which Toren's apps have to do in software: the first frame of Pictures takes under half a second in QEMU instead of more than ten (GUI-177).
- A double click just after switching to a window is no longer taken for a single one. The time of a press is read at the press, not when the app's loop pass began (GUI-178).

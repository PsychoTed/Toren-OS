### GUI: a click right after a focus change is no longer lost (GUI-153)

- When focus moved to a window, the compositor dropped all keys and pointer events for it until its app had read the "all keys released" marker. An app that was busy drawing lost the click or drag that followed. The input now waits in order behind the marker. Only a full queue still drops input.
- As a result, the click that focuses a window also reaches the app under it.
- `apps/toren_qemu.py` waits until the compositor reports the pointer at its target (`gui-pointer:`, feature `test-menu-trace`) before it presses a button. Under load, QEMU sent the press before the motion was finished, and homing against the screen edge could leave the pointer in the wrong place.

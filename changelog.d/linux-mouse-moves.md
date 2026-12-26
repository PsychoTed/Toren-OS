### Linux programs can ask how far the mouse moved

The Wayland server has two more protocols: one tells a program how far the mouse moved
(`zwp_relative_pointer_manager_v1`), and in the other it can ask for the mouse to be held in one place or inside its window
(`zwp_pointer_constraints_v1`). The mouse is never held, and the program is not told that it is. Wine opens no window on
Wayland without the two.

### The pointer shows a beam over text and a hand over links

- An app can now say what the pointer looks like over its window, from a fixed list: the arrow, a beam, a hand and the four arrows for
  what can be dragged (GUI protocol 29). The Terminal shows the beam. Linux programs that name a shape (`wp_cursor_shape_v1`) get
  the same; those that only send a picture of their own keep the arrow.
- Toren draws every shape itself. An app cannot send a picture, hide the pointer, or change it over anything but its own window.

### Old Windows installers get a window

- A private mapping of a file still shows what other programs change in the file's memory after the program made it
  executable. The program gets a copy of a page only when it runs code there or writes to it, so no page is ever writable
  for one program and code for another. Before, the whole mapping became a copy at once. Wine makes everything that an old
  32-bit program may read executable, also the data that its programs share, so the installer of Steam did not find the
  window classes made after that, and ended without a window.

### The leak check says what is left

- It measured once, right after the last thread had left the list, and the last of what such a thread has is given back a moment later. It now measures
  for up to three seconds, says how long it took, and names the size of what never comes back, which still fails (#1389).

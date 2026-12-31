### Windows programs: Wine's desktop is started again when it ends too early (DOS-322, #1192)

- On a slow or busy computer Wine's desktop could end before it was ready, and the program then never got a window. It is now started again until it is there, for half a minute or more, before the program starts.

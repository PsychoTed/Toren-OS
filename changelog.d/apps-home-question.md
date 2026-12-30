### Apps: Toren asks before a program reaches your home network

- When an installed Linux or Windows program first tries to reach a device on your home network, such as your own server, a window asks
  whether it may. The connection waits for your answer, for a minute at most, so the page loads as soon as you allow it. Before, the program was refused without a word.
- Your answer is kept. Change it with the padlock at the top of the screen.
- `net-service` can hold a program's connections to the home network until the user has answered (`ASK`), and tells who asks that the program has tried (`TRIED`).

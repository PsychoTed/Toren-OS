### Apps: you decide what an installed program may do

- The Permissions page of an installed Linux or Windows program has switches for the internet, other devices on the home network,
  and sound. Click the padlock with the program's name beside the start button. A change takes effect at once, while the program runs, and stays after a
  restart.
- The internet and sound are on at first if the program asks for them. The home network is off until you switch it on.
- `net-service` can change what a program may do in the network while it runs (`CHANGE`), and ends the connections that it may no longer have.
  `sound-service` can silence one (`SILENCE`).
- The compositor writes which app stopped unexpectedly as one line to the log, so that another program's line cannot end up inside it.

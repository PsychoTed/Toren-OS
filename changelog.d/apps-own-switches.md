### Apps: switches for Weather and Music

- Weather has a switch for the internet and Music one for sound, in the list of what every app may do and behind the padlock. They take effect at once, also while the app is open, and stay after a restart.
- The session launcher tells the desktop by which badges the network and the sound service know an app, and can start one without the internet (ABI `app-switches`).
- The worker for installed apps keeps the choices for Toren's own apps too, and tells the services (protocol 14 version 11: `RUNS`).
- `sound-service` can silence an app that the kernel started too, not only the programs of the shell. `apps/check-music-player.py` listens to it.
- When the network or the sound service has crashed and is started again, Toren's own apps that were open have no internet and no sound until they are opened again, so nobody gets back what the user took (DOS-327).
- A program that plays notices that the sound service has crashed. Music stood still for good before.

### The first app on the internet

- **Weather**, a new app: the weather now and for seven days in 92,000 towns all over the world. You choose a country and search for the town; the search stays in the computer. The town is remembered.
- You choose the weather service among those that cover the town: Open-Meteo and MET Norway for the whole world, SMHI for the Nordic and Baltic countries. The app asks over an encrypted connection and sends the town's position to about 10 km. The window says what the chosen service gets to know.
- An app reaches the internet when its manifest asks for `network` (ADR-0053, ABI 0.67). It does not reach the home network, and nothing can connect to it.
- New library `user/toren-weather`, which gets the forecast without a window, with one file for each weather service. `toren-web` can fetch a whole answer from a web server, with its headers.

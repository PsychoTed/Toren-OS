### The first app on the internet

- **Weather**, a new app: the weather now and for seven days in a town that you choose from a list. It asks Open-Meteo, over an encrypted connection, and sends nothing but the town's position to about 10 km. The town is remembered.
- An app reaches the internet when its manifest asks for `network` (ADR-0053, ABI 0.67). It does not reach the home network, and nothing can connect to it.
- New library `user/toren-weather`, which gets the forecast without a window. `toren-web` can fetch a whole answer from a web server.

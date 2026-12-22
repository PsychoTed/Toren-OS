### Driver VM: `wifi` tells a missing card from a missing name
- `wifi` alone says that the card is ready and how to join a network, or that Linux finds no Wi-Fi card.
- The guest turns off the card's power saving. On a Surface Pro 2 the first pings after joining took up to 800 ms with it,
  and 9 ms without (23 of 24). That is a likely link, not a proven one. It costs battery; a setting is missing (DOS-249, #774).
- Tried on a real card for the first time: a Surface Pro 2 joined a WPA2 network and reached the internet through Linux's
  driver.

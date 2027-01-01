### Smoother video on computers with two cores

- **On a computer with at most two cores, web pages share cores with other programs** (ADR-0075, amendment). They had one to themselves, and with so few cores the browser mostly waited for its turn. In a test film on
  a laptop with two cores Firefox dropped about 175 of 1710 pictures at 1440p instead of 1077, and 74 instead of 125 at 720p. Linux on the same laptop drops none.
- **What it costs:** there a web page can find out something about what runs on the same core. Virtual machines still have a core to themselves, and with more than two cores web pages do too. `security` and Settings say
  what holds, and the level Locked, where one thread of each core works, prevents it on any computer.

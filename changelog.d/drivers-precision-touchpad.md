### Touchpads work as in Windows: tap, right click and two-finger scrolling

- A precision touchpad on I2C (most laptops since about 2016) is now asked to say where each finger is, instead of pretending to
  be a mouse. A tap clicks, a tap and a finger that stays drags, a tap with two fingers or in the lower right corner is a
  right click, and two fingers scroll with the page following them. Pressing the pad in its lower right corner is a right
  click too.
- The pointer stays where it is when a finger rests on the strip with the buttons or presses there. Palms, and what begins at
  the sides, move nothing.
- A pad that is none of these, or refuses, works as a mouse as before.
- The hardware log (`log hw`) has the pad's own description and its first 64 reports, so that a fault on a pad that nobody
  here has can be found from the log.
- Tested with made-up fingers only. It has not been tried on a real pad. Part of
  [#733](https://github.com/PsychoTed/Toren-OS/issues/733).

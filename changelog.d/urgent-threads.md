### The kernel gives sound priority
- The threads of the sound guest are chosen before all others, and take a busy core at once when they wake, for at most 10 ms of every 40 (ADR-0071, decided). With every core busy, in QEMU, a woken thread waits 0.02 to 0.06 ms instead of 5 to 20.
- A core can ask itself to reschedule: a thread woken on a busy core no longer waits for the next tick there if it is urgent.

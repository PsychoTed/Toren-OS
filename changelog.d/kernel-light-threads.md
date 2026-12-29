### Programs that wait get their turn at once when the processor is busy

- A download no longer comes to a near halt while programs compute on every core: 2.3 to 2.8 MB/s instead of 0.10 on two cores in QEMU. A thread that has used less than 10 ms of the last 40 takes a core from one that has used more when it wakes, instead of waiting for the next tick. The same holds for anything that several programs do together.
- Sound still goes before everything else, and each core gives such threads at most half of its time before others, so no program and no flood from the network can shut out the rest. A proposal in [ADR-0071](docs/adr/0071-graphics-sound-and-other-devices.md).

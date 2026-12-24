### An installed disk starts with Secure Boot on (#324)

- A disk installed from an ISO that was made with a key starts with Secure Boot on. A small program of Toren's own (`boot/selector`) comes first instead of
  a Limine: it starts one of the two system slots, and the firmware checks that slot's signature. If one slot is refused, it says so and
  starts the other version.
- Disks from an ISO without a key are as before.
- Not yet: with a key, the language is English and the keyboard layout US until the disk is unlocked. Not tried on a real computer.

### Keys no longer wait for the clock (DOS-243)

- A key from a USB or I2C keyboard goes to the program that owns the screen at once. Before, it waited for the kernel's input loop, which looked every 10 ms.
- In the text console, a key from any keyboard and input on the serial port wake the input loop. In QEMU the time from a key on the serial port to its echo went from 6 ms (median) to 1 ms.
- A core that has nothing to do runs the thread that a device's interrupt woke, instead of waiting for its next clock tick when no other core was idle. This makes all drivers in user space answer sooner on a computer with one free core.

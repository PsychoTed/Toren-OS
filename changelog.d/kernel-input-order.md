### A key no longer overtakes a mouse click (DOS-250)

- With a PS/2 keyboard and mouse, keys and clicks reach programs in the order they came. Before, the kernel took all waiting keys before any waiting mouse data. If it was late, a program could get a key before an earlier click and act on the wrong thing or ignore the key.

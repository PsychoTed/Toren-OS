### Apps are fetched while they are written to the disk

- The package service fetches the next pack of an app over a connection of its own while it writes the last one. Before, the network stood still meanwhile. At most 16 MB wait in memory. Counted with a simulated stick that writes 10 MB/s, Firefox with its runtime takes 198 seconds instead of 248 when the server sends 5 MB/s, and 224 instead of 317 at 2.5 MB/s. Not measured on a real stick.

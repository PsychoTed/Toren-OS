### Linux programs read files that they got from another program themselves

- When several processes have the same open file, and so the same position in it, the service that they share read the file for them, in pieces of 4 KiB, and all others waited meanwhile. Now it only moves the position, and the process reads for itself, without its lock. Steam gets most of its files from Wine's server like that.

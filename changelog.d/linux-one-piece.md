### Linux programs: a large read or write is one piece for other programs (DOS-358)

- Programs that share an open file and read or write more than 64 KiB at once could each get or leave a mixture. A call now takes its whole part of the file first, as the others then see it.

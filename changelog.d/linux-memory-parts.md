### Linux: programs take less of the memory that they never use

- Memory that a Linux or Windows program asks for in pieces of more than 1 MiB is only taken when the program uses it, 256 KiB at a time. Before, that
  went for pieces of more than 32 MiB. Steam's 16 processes have most of theirs in smaller ones.
- A program that asks for up to 32 MiB when there is not as much left is told so, as before.

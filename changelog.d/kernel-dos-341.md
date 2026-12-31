### A program is no longer refused what another one has given up (DOS-341)

- The kernel looked up which system calls a program has given up (`give_up_syscalls`, ADR-0063) with interrupts on, in two
  steps. A thread that moved to another CPU between them got the answer for the program that runs on its old CPU. A program
  could then be refused a call for no reason, which can end the driver VM and the network with it while Firefox runs; and
  one that had locked itself in could now and then make a call that it had given up. It is now looked up before interrupts
  are on. The self-test `given_up_moves` forces the move, both ways.
- `vm-host` says whether it ended because of the guest's CPU or of what its cards lead to.

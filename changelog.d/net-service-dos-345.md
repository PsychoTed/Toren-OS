### Programs may have more connections (DOS-345)

- A program could have 32 connections to the network at the same time, and all programs together 64. Firefox holds about 30 for
  one page with many pictures, so two such pages could fail ("No buffer space available"). Now it is 192 and 256.

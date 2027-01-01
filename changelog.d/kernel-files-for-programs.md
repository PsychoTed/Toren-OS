### Memory: files that programs map no longer use up the desktop's reserve (DOS-351)

- The file service had them in the reserve for the compositor and the unlock screen, up to 112 MiB, which is all of it. They are in the memory for ordinary programs now, and there are fewer of them while that is almost full.
- The reserve has room for the page tables of the pages that the file service lends: 0.3 % of the memory.

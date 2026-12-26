### Changes of the ABI no longer conflict

- The kernel's ABI version is counted from the files in `kernel/abi.d`, one for each change, instead of being
  written on a line that every such change edits. Each change gets its own number when it is merged, and
  `tools/abi.sh list` shows which. ABI 0.86 is the last number written by hand.

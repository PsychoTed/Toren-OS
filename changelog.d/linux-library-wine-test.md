### Linux library: a small Windows program runs through Wine in the tests

- The tests of the Linux library run Wine 9.0 with a small Windows program in text mode, which prints, uses a file and threads, and makes code while it runs. Its output is the same as natively. Toren itself cannot run Wine yet: `docs/COMPATIBILITY.md` lists what the kernel still needs.

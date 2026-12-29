### Linux: Windows games run with Proton (ADR-0072)

- A Windows program that uses Direct3D starts with Proton, all others with Wine as before. Toren finds out by itself
  from the program's file.
- When Proton is missing, the Apps menu asks. "Get Proton" opens its page in the app library, which shows the size
  (758 MB) and installs it from Flathub.
- A click with the right button on a Windows program in the Apps menu starts it with Wine or with Proton, and that choice
  stays. The program keeps its `C:` and what is saved there.
- The processor draws until graphics cards work in Toren, so games are slow.

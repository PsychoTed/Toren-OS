### TFS: Changes of system files can be undone, and give way when the desktop does not start

- "Undo changes..." in Files, while the system is unlocked, lists how the user's own system files were at each unlock, and last
  the system as it came with Toren (ADR-0064 section 4). An unlock with nothing changed since the last one saves no new state.
- After two starts in a row in which the desktop did not run for a minute, the user's own system files are left out. The
  desktop and Files say so, and "Use them again" in Files takes them back. Nothing is deleted (ADR-0064 section 5).
- The system log names each system file that is replaced or restored, and says when all are undone, left out or used again.
- Files shows "Your own, not in use" also in a start without the user's changes.

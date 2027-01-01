# ADR-0083: What a Windows installer puts on its desktop comes on Toren's, once

- **Status:** Proposal
- **Type:** Architecture, security boundary, protocol
- **Date:** 2027-01-01
- **Builds on:** [ADR-0038](0038-filesystem-layout-and-volume-names.md) (a `C:` for each Windows program), [ADR-0082](0082-shortcuts-to-programs.md) (shortcuts)

## Why

A Windows installer puts a shortcut on the desktop of its `C:`, often after asking the user. Nobody sees that desktop in Toren. The program must not get the user's own folder `Desktop` for it: it
could then read and delete what is there.

## Decision

1. **The worker for installed programs looks in the `C:`**, in the folder `Desktop` of each user and of all users. The program itself asks for nothing and learns nothing.
2. **The shortcut is made anew**, by the compositor, as for "Put on the desktop" (ADR-0082): an id, and the picture that the menu has. Of the `.lnk` only the name and the program that it starts are read. So it
   can start that program and nothing else, without the arguments that the `.lnk` has.
3. **It is the program in the Apps menu**, where there is one: the shortcut in the Start menu with the same name, or else one that starts the same file. One that is only on the desktop is in the Apps menu from now on.
   One to something that is not in the `C:` is left out.
4. **Each comes once.** The worker writes it down (`<id>/desktop`, beside the `C:`, where the program cannot reach) before the compositor puts it there. When the user deletes it, it does not come back. If
   Toren stops in between, it is missing, and "Put on the desktop" makes it.
5. **At most eight for each program, ever.** A program cannot fill the user's desktop.
6. **The compositor looks when a Windows program closes a window or ends**, and as before when the Apps menu opens.

## What was not chosen

- **A link from the `C:` to the user's `Desktop`**, as Wine makes on Linux. See "Why".
- **Asking the user each time.** Most installers have asked already, and deleting an icon is as quick as an answer.
- **Linux apps.** They have no such wish to read: it is the user who puts them there, from the Apps menu.

## Limits

- Programs that were installed before get their shortcuts the first time that the list is made after the update.
- A program in a folder that the user has removed leaves its shortcut on the desktop, as in ADR-0082.

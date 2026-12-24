### Linux programs can be stopped and continued

- Ctrl+Z, `fg`, `bg` and `jobs` work for Linux programs in a terminal of their own (`foot`, `tmux`, `script`): `SIGSTOP`, `SIGTSTP`, `SIGTTIN` and `SIGTTOU` stop a program and `SIGCONT` continues it, `wait4` and `waitid` tell the parent, and only the group in front reads from its terminal. Not in Toren's own terminal yet, which has no such groups. No kernel change.
- `waitid` can look without taking (`WNOWAIT`).

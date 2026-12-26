### Programs in an installed app can lock themselves in

A program in an app can give up its rights as Chromium's processes do (ADR-0063). The app's own files, its runtime's and
its data are behind a capability each, and until now the lock worked only for a program with one. It loses all of
them, and keeps only the files that it had open, with the rights that it had to them.

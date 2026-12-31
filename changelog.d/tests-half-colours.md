### Tests: a colour that is only half written no longer moves the output

- The QEMU tests read Toren's console while it is written. When a colour at the end was only there in part, they counted it as text and lost the first letters of what came next (DOS-337).

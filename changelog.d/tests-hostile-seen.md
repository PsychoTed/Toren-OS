### Tests: the hostile Linux program knows more than one way past the library (DOS-353)

- `linux-confine` and `linux-filter` failed when the compiler made the library's code a little different, because one way was in a single place. If there is none, the message says what the code looked like.

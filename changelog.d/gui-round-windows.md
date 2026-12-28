### Round window corners for every program (ADR-0070)

- The whole window has round corners now, whoever drew what is in it: Toren's apps, Linux and Windows programs. Before, only a thin frame around it was round and the program's own corners were square.
- The usual corner radius is 12 pixels instead of 8, and the system's gold frame has the same. `theme.corner_radius` changes it for ordinary windows, 0 for square ones. Maximized, tiled and full-screen windows stay square.
- The terminal has a margin around its text.

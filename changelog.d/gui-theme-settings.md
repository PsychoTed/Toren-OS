### GUI: live colour overrides and saved theme preferences

- Set individual colour roles with `settings set theme.override.<role> "#RRGGBB"`. The service checks contrast and reserved colours before committing. `theme reset` restores the theme without changing desktop layout.
- Save corner radius, shadow and wallpaper glass settings ahead of rendering support. High Contrast keeps glass disabled.
- GUI-136 and GUI-137: fetch colours, style and language at one revision and retry failed refreshes. Correct the settings service description in the README.

### GUI: one font for all apps (DOS-279, #920)

- The apps and the file dialog no longer carry a copy of Noto Sans each. The font is a file of the system (the boot module `font-regular.ttf`), and the kernel gives every program with a window of the toolkit the same read-only memory object with it (`font-regular`, ABI `shared-font`, ADR-0033 section 5). Each of the 12 programs is 0.62 MB smaller, and the ISO, which has them twice, 14 MB.
- The toolkit reads the font where it lies. It used to copy it to the app's heap as well.

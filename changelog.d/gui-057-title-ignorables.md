### GUI-057

- The window title filter strips every Default_Ignorable code point (Unicode 16/17), including the
  soft hyphen, U+2060-2064 and tag characters. It keeps ZWJ/ZWNJ between visible characters,
  VS15/VS16 after a character, Mongolian variation selectors after a Mongolian letter and the three
  RGI subdivision flags, and drops leading, repeated and trailing joiners (GUI-057).

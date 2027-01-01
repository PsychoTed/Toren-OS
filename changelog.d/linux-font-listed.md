### Windows programs: Toren's font is listed as installed

Toren gives Windows programs its own font where they ask for Arial and some others. The file was in the `C:`, but not in Windows' list of
installed fonts. Programs that draw text with DirectWrite only know the fonts in that list, so for them nothing stood in for Arial. Steam
wrote an error report for it at each start ("Couldn't get string length"), which ran beside its start for 10 s and sometimes for minutes.
The font is in the list now, also in a `C:` that is there already.

# status: machine-translated
# Der Skriptausführer (user/rhai-runner, ADR-0040). Rhais eigene Fehlerdetails bleiben englisch.
rhai-usage = Verwendung: rhai <Datei> [Argumente]
rhai-no-file-service = Kein Dateidienst: Skripte werden aus TFS gelesen
rhai-not-found = { $file }: Datei nicht gefunden
rhai-too-large = { $file }: größer als die { $kib } KiB, die ein Skript haben darf
rhai-read-failed = { $file }: konnte nicht gelesen werden ({ $reason })
rhai-not-text = { $file }: keine Textdatei (UTF-8)
rhai-syntax = { $file }, Zeile { $line }, Spalte { $column }: Syntaxfehler: { $detail }
rhai-error = { $file }, Zeile { $line }, Spalte { $column }: { $detail }
rhai-limit-operations = { $file }: nach { $count } Operationen angehalten (die Grenze für ein Skript)
rhai-limit-time = { $file }: nach { $seconds } Sekunden angehalten (die Grenze für ein Skript)
rhai-limit-depth = { $file }: angehalten: Funktionen riefen sich mehr als { $levels } Ebenen tief auf
rhai-limit-size = { $file }: angehalten: ein Wert wurde zu groß ({ $what })
rhai-limit-memory = { $file }: angehalten: das Skript hat mehr als { $mib } MiB Speicher belegt

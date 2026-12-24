# Skriptköraren (user/rhai-runner, ADR-0040). Rhais egna feldetaljer förblir engelska.
rhai-usage = Användning: rhai <fil> [argument]
rhai-no-file-service = Ingen filtjänst: skript läses från TFS
rhai-not-found = { $file }: filen finns inte
rhai-too-large = { $file }: större än de { $kib } KiB ett skript får vara
rhai-read-failed = { $file }: kunde inte läsas ({ $reason })
rhai-not-text = { $file }: inte en textfil (UTF-8)
rhai-syntax = { $file }, rad { $line }, kolumn { $column }: syntaxfel: { $detail }
rhai-error = { $file }, rad { $line }, kolumn { $column }: { $detail }
rhai-limit-operations = { $file }: stoppat efter { $count } operationer (gränsen för ett skript)
rhai-limit-time = { $file }: stoppat efter { $seconds } sekunder (gränsen för ett skript)
rhai-limit-depth = { $file }: stoppat: funktioner anropade varandra mer än { $levels } nivåer djupt
rhai-limit-size = { $file }: stoppat: ett värde blev för stort ({ $what })
rhai-limit-memory = { $file }: stoppat: skriptet använde mer än { $mib } MiB minne

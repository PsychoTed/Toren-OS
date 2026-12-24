# The script runner (user/rhai-runner, ADR-0040). Rhai's own error details stay English.
rhai-usage = Usage: rhai <file> [arguments]
rhai-no-file-service = No file service: scripts are read from TFS
rhai-not-found = { $file }: no such file
rhai-too-large = { $file }: larger than the { $kib } KiB a script may be
rhai-read-failed = { $file }: could not be read ({ $reason })
rhai-not-text = { $file }: not a text file (UTF-8)
rhai-syntax = { $file }, line { $line }, column { $column }: syntax error: { $detail }
rhai-error = { $file }, line { $line }, column { $column }: { $detail }
rhai-limit-operations = { $file }: stopped after { $count } operations (the limit for one script)
rhai-limit-time = { $file }: stopped after { $seconds } seconds (the limit for one script)
rhai-limit-depth = { $file }: stopped: functions called each other more than { $levels } levels deep
rhai-limit-size = { $file }: stopped: a value grew too large ({ $what })
rhai-limit-memory = { $file }: stopped: the script used more than { $mib } MiB of memory

# status: machine-translated
# L'exécuteur de scripts (user/rhai-runner, ADR-0040). Les détails d'erreur de Rhai restent en anglais.
rhai-usage = Utilisation : rhai <fichier> [arguments]
rhai-no-file-service = Aucun service de fichiers : les scripts sont lus depuis TFS
rhai-not-found = { $file } : fichier introuvable
rhai-too-large = { $file } : plus grand que les { $kib } Kio autorisés pour un script
rhai-read-failed = { $file } : lecture impossible ({ $reason })
rhai-not-text = { $file } : pas un fichier texte (UTF-8)
rhai-syntax = { $file }, ligne { $line }, colonne { $column } : erreur de syntaxe : { $detail }
rhai-error = { $file }, ligne { $line }, colonne { $column } : { $detail }
rhai-limit-operations = { $file } : arrêté après { $count } opérations (la limite d'un script)
rhai-limit-time = { $file } : arrêté après { $seconds } secondes (la limite d'un script)
rhai-limit-depth = { $file } : arrêté : des fonctions se sont appelées sur plus de { $levels } niveaux
rhai-limit-size = { $file } : arrêté : une valeur est devenue trop grande ({ $what })
rhai-limit-memory = { $file } : arrêté : le script a utilisé plus de { $mib } Mio de mémoire

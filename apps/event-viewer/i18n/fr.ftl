# Observateur d'événements (apps/event-viewer). Machine-translated.

event-viewer-title = Observateur d’événements

everything = Tout
crashes = Plantages et erreurs
newest-first = Plus récents d’abord
up-to-date = Rien de nouveau
show-new = { $n ->
    [one] Afficher { $n } nouveau
   *[other] Afficher { $n } nouveaux
}

from-all = Tous ({ $n })
from-services = Services système ({ $n })
from-programs = Programmes ({ $n })
from-kernel = Noyau ({ $n })
from-hardware = Matériel ({ $n })

entries = Événements
time = Heure
source = Source
what = Ce qui s’est passé
kernel = Noyau
started-program = Programme { $n }
gone = { $n ->
    [one] { $n } ligne plus ancienne manque ici : le journal était plein.
   *[other] { $n } lignes plus anciennes manquent ici : le journal était plein.
}

nothing = Il n’y a rien ici.
no-crashes = Aucun problème ici depuis le démarrage de l’ordinateur.
no-hardware-crashes = Les lignes du matériel n’ont pas de niveau. Choisissez Tout pour les lire.
no-programs = Aucun programme n’a planté depuis le démarrage. Ce que les programmes écrivent n’est jamais journalisé.

hint = Choisissez une ligne pour la lire en entier.
process = Processus { $n }
since-start = Les journaux commencent au démarrage de l’ordinateur. Pour les garder, enregistrez-les dans Paramètres, page Journaux.
hardware-off = Le journal du matériel est désactivé. Il s’active dans Paramètres, page Journaux.
lost = { $n ->
    [one] { $n } ligne n’a pas pu être écrite car le journal était occupé.
   *[other] { $n } lignes n’ont pas pu être écrites car le journal était occupé.
}

fault-memory = Planté : il a utilisé de la mémoire qu’il n’a pas.
fault-stack = Planté : sa pile était pleine.
fault-write = Planté : il a écrit dans de la mémoire en lecture seule.
fault-code = Planté : il a tenté d’exécuter autre chose que du code.
fault-other = Planté : le processeur l’a arrêté.
panicked = Planté : il a trouvé une erreur en lui-même et s’est arrêté.
panicked-at = Planté : il a trouvé une erreur en lui-même et s’est arrêté, à { $file } ligne { $line }.

event-boot = Toren { $version } a démarré.
event-cpu-exception = Le processeur a arrêté le noyau.
event-kernel-panic = Le noyau a trouvé une erreur en lui-même et s’est arrêté.
event-no-memory = Il n’y avait pas assez de mémoire.
event-selftest = L’autotest est terminé : { $passed } sur { $total } réussis.
event-wx = De la mémoire est à la fois modifiable et exécutable. Cela ne doit jamais arriver.
event-setting = Le réglage { $setting } a été modifié.
event-reclaimed = { $n } Mo utilisés par le démarrage de l’ordinateur sont de nouveau libres.
event-cores = { $n } cœurs de processeur sur { $total } ont démarré.
event-revoked = De la mémoire partagée a été reprise à un programme.
event-wallpaper = Le fond d’écran n’a pas pu être affiché.
event-unknown = Un événement que cette version ne connaît pas.

no-access = Les journaux ne peuvent pas être lus
no-access-help = Ouvrez l’Observateur d’événements depuis le menu Apps.

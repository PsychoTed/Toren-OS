# Performances (apps/usage). Machine-translated.

usage-title = Performances

processor = Processeur
memory = Mémoire
programs = Programmes
cores = { $n ->
    [one] { $n } cœur
   *[other] { $n } cœurs
}
memory-mb = { $used } sur { $total } Mo
memory-gb = { $used } sur { $total } Go
threads-running = { $n ->
    [one] { $n } thread
   *[other] { $n } threads
}
share = Programme choisi : { $n } %
processor-graph = Utilisation du processeur pendant la dernière minute, maintenant { $n } %
memory-graph = Utilisation de la mémoire pendant la dernière minute, maintenant { $n } %
threads-graph = Threads pendant la dernière minute, maintenant { $n }
core = Cœur { $core } : { $n } %

percent = { $n } %
under-one = moins de 1 %
kb = { $n } Ko
mb = { $n } Mo
gb = { $n } Go

running = Programmes en cours
name = Programme
type = Type
instances = Nombre
threads = Threads
kernel = Noyau de Toren
started-program = Programme { $n }
linux-program = Programme Linux { $n }
type-kernel = Système
type-toren = Toren
type-other = Programme
type-linux = Linux
ascending = Plus petits d'abord
descending = Plus grands d'abord
hint = Choisissez un programme pour voir sa part dans les graphiques.
chosen = Le programme choisi a sa propre ligne dans les graphiques, de cette couleur.
not-all = Il y a plus de programmes que l'on ne peut en afficher.

no-access = Les chiffres ne peuvent pas être lus
no-access-help = Ouvrez Performances depuis le menu Applications.

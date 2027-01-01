# status: machine-translated
# Fichiers (apps/files, ADR-0045).

files-title = Fichiers

back = Précédent
forward = Suivant
up = Dossier parent
refresh = Actualiser
menu = Menu

new-folder = Nouveau dossier
new-document = Nouveau document texte
new-shortcut = Nouveau raccourci
open = Ouvrir
show-in-files = Afficher dans Fichiers
open-with = Ouvrir avec…
start-file = Lancer enfermé…
start-windows = Lancer…
rename = Renommer
cut = Couper
copy = Copier
paste = Coller
remove = Supprimer
create = Créer
cancel = Annuler
stop = Arrêter

keys-rename = F2
keys-refresh = F5
keys-cut = Ctrl+X
keys-copy = Ctrl+C
keys-paste = Ctrl+V
keys-remove = Suppr
keys-new-folder = Ctrl+Maj+N

places = Emplacements
place-home = Dossier personnel
place-desktop = Bureau
place-documents = Documents
place-pictures = Images
place-downloads = Téléchargements
place-music = Musique
place-videos = Vidéos
place-system = Système
place-network = Réseau
network-later = Toren n’a pas encore de réseau
network-later-help = Les dossiers partagés seront affichés ici.

contents = Contenu du dossier
name = Nom
modified = Modifié
kind = Type
size = Taille
ascending = Croissant
descending = Décroissant

kind-folder = Dossier
kind-file = Fichier
kind-typed = Fichier { $type }
kind-link = Lien
kind-shortcut = Raccourci
size-bytes = { $n } o
size-kb = { $n } Ko
size-mb = { $n } Mo
size-gb = { $n } Go

items = { $n ->
    [one] { $n } élément
   *[other] { $n } éléments
}
empty = Ce dossier est vide.
new-folder-name = Nom du nouveau dossier : { $name }|
new-document-name = Nom du nouveau document texte : { $name }|
rename-to = Nouveau nom : { $name }|
remove-file = Supprimer définitivement « { $name } » ?
remove-folder = Supprimer définitivement « { $name } » et tout son contenu ?
copying = Copie… { $n } terminés
removing = Suppression… { $n } terminés
stopped = Arrêté. Ce qui était terminé reste.
cut-done = « { $name } » sera déplacé quand vous le collerez.
copy-done = « { $name } » sera copié quand vous le collerez.
links-skipped = Copié, mais sans { $n ->
    [one] un lien
   *[other] { $n } liens
}.
no-app = Aucune appli ne peut encore ouvrir « { $name } ».
not-opened = Impossible d’ouvrir « { $name } ».
no-choice = Le choix d’un programme ne peut pas s’ouvrir maintenant.
link-closed = C’est un lien créé par un programme Linux. Fichiers ne suit pas les liens.

error-not-found = Il n’est plus là.
error-denied = Ce n’est pas autorisé ici.
error-no-space = Le disque est plein.
error-exists = Ce nom est déjà pris ici.
error-name = Un nom ne peut pas contenir / ni dépasser 255 octets.
error-into-itself = Un dossier ne peut pas être placé dans lui-même.
error-busy = Le disque est occupé. Réessayez.
error-failed = Cela n’a pas fonctionné.

opening = Ouverture de vos fichiers…
access-off = Fichiers ne peut pas voir vos fichiers
access-off-help = Activez-le dans le menu des apps, sous Autorisations des apps.
access-none = Vos fichiers sont inaccessibles pour le moment
try-again = Réessayer

place-trash = Corbeille
restore = Restaurer
remove-for-good = Supprimer pour de bon
empty-trash = Vider la corbeille
trash-contents = Contenu de la corbeille
removed = Supprimé
was-in = Était dans
trashed = « { $name } » est dans la corbeille.
trash-no-space = Le disque est plein. Maj+Suppr supprime sans passer par la corbeille.
restored = « { $name } » est de retour dans { $folder }.
restored-home = « { $name } » est de retour dans le dossier personnel.
restore-first = Restaurez-le d’abord, puis ouvrez-le.
trash-is-empty = La corbeille est vide.
empty-question = Supprimer définitivement { $n ->
    [one] l’unique élément
   *[other] les { $n } éléments
} de la corbeille ?

system-items = { $n ->
    [one] 1 élément
   *[other] { $n } éléments
}. Vous pouvez regarder ici, mais rien modifier.
system-empty = Rien à afficher. Les réglages et mots de passe ne sont jamais listés ici.
system-only-look = Vous pouvez regarder le système ici, mais pas le modifier.
system-closed = Le système ne peut pas être affiché pour le moment.

# Changing files of the system, after an unlock (ADR-0064).
system-unlock = Modifier les fichiers système…
system-waits = Appuyez sur Ctrl+Alt+Suppr et répondez là. Aucun programme ne peut y lire ce que vous tapez.
system-open = Déverrouillé encore { $n } min. Copiez un de vos fichiers, puis remplacez-en un dans system/assets.
system-locked-again = Le système est de nouveau verrouillé.
system-only-replace = Les fichiers de system/assets peuvent être remplacés. Rien d’autre du système n’est modifiable.
replace = Remplacer
restore-original = Rétablir l’original
lock-now = Verrouiller
replaced = « { $name } » est maintenant votre fichier. L’original est conservé.
replaced-logo = « { $name } » est maintenant votre fichier. Il s’affiche sur un fond d’écran à vous.
original-back = « { $name } » est de nouveau l’original.
kind-own = Le vôtre
kind-own-aside = Le vôtre, inutilisé
error-too-large = Le fichier est trop grand pour cela.
undo-changes = Annuler des changements…
go-back = Revenir
states = Revenir, dans les changements des fichiers du système, à :
state-at = Comme le { $time }
state-original = Le système tel que livré avec Toren
states-help = Vos propres fichiers ne sont pas touchés.
undo-all-question = Reprendre l’original de chaque fichier du système ?
undo-question = Revenir à l’état du { $time } ?
undo-later-question = Revenir à l’état du { $time } ? Les états suivants seront perdus.
undone = Vos fichiers du système sont comme le { $time }.
undone-all = Chaque fichier du système est de nouveau l’original.
use-again = Les réutiliser
used-again = Vos propres fichiers du système serviront de nouveau au prochain démarrage.
system-skipped = Vos fichiers du système ne servent pas : le bureau s’est arrêté tôt deux fois avec eux.

# The apps' private data, after the same unlock (ADR-0045 section 10).
place-apps = Données d’apps
apps-closed = Voici ce que vos applications ont enregistré
apps-closed-help = Il peut y avoir des mots de passe et des cookies : ouverture après Ctrl+Alt+Suppr.
apps-unlock = Ouvrir les données…
apps-open = Déverrouillé encore { $n } min. Modifier ici peut casser une application.
apps-copy-first = Copiez d’abord « { $name } » dans un de vos dossiers, puis ouvrez-le.
apps-empty = Aucune application n’a encore rien enregistré.

# The desktop itself, which Files draws (ADR-0081).
desktop-contents = Le bureau
more-entries = { $n } de plus…

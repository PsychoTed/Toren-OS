# status: machine-translated
# La boîte de dialogue de fichiers de confiance (apps/powerbox, ADR-0037).

open-title = Ouvrir un fichier : { $app }
save-title = Enregistrer un fichier : { $app }
folder-title = Choisir un dossier : { $app }
open-hint = Choisissez un fichier à ouvrir.
open-write-hint = Choisissez un fichier à ouvrir. L’app pourra le modifier.
save-hint = Choisissez un dossier et saisissez un nom d’enregistrement.
folder-hint = Choisissez un dossier pour l’app.
folder-write-warning = L’app pourra voir et modifier tout le contenu de { $folder }.
folder-read-warning = L’app pourra voir tout le contenu de { $folder }.
up = Dossier parent
cancel = Annuler
open = Ouvrir
save = Enregistrer
choose-folder = Choisir ce dossier
entry-folder = { $name }/
file-name = Nom du fichier : { $name }
filter = Affichés : { $label } ({ $extensions })
empty-folder = Ce dossier est vide.
error-list = Ce dossier ne peut pas être ouvert.
error-name = Saisissez un nom de fichier valide.
more-above = { $count } de plus au-dessus
more-below = { $count } de plus en dessous

keep-file = Laisser { $app } rouvrir ce fichier plus tard
keep-folder = Toujours autoriser { $app } dans { $folder }
read-only = Lecture seule : l’app ne pourra pas le modifier

start-title = Lancer un programme inconnu ?
start-question = Lancer « { $name } » ?
start-from = Il ne vient pas de la bibliothèque d'applications.
start-locked = Il est enfermé : sans réseau et sans vos fichiers.
start-folder = Ce qu'il enregistre est supprimé avant le suivant.
start-windows = Il s’exécute dans Wine : avec internet, mais sans vos fichiers.
start-windows-folder = Il a son propre disque C:, que les autres ne voient pas.
start = Lancer

# The question when an installed app tries to reach the home network.
home-title = Joindre votre réseau domestique ?
home-app = « { $name } »
home-question = veut joindre un appareil de votre réseau domestique.
home-what = Votre routeur, des imprimantes et d’autres appareils y sont.
home-later = Le cadenas en haut de l’écran permet de changer d’avis.
home-allow = Autoriser
home-deny = Ne pas autoriser

page-title = Autorisations : { $app }
page-intro = Ce que { $app } peut faire. Les changements s'appliquent tout de suite.
page-internet = Peut utiliser Internet
page-network = Peut joindre les autres appareils de votre réseau domestique
page-sound = Peut jouer du son
page-all-files = Peut utiliser tous vos fichiers : les voir, modifier et supprimer
page-not-all = Jamais les réglages, les mots de passe ou ce que gardent les autres apps.
page-graphics = Dessine avec :
page-graphics-automatic = Automatique
page-graphics-always = Carte graphique
page-graphics-never = Processeur
page-graphics-card = Au prochain démarrage, il dessine avec la carte graphique.
page-graphics-fetch = Avec la carte graphique, une fois mis à jour dans la bibliothèque d'applications.
page-graphics-processor = Au prochain démarrage, il dessine avec le processeur.
page-no-camera = Caméra et microphone : Toren ne peut pas encore les utiliser.
page-files = Peut demander à ouvrir et enregistrer des fichiers
page-write = Peut modifier les fichiers qu'elle ouvre, et les dossiers
page-home = Peut voir tout votre dossier personnel et regarder les fichiers du système, sauf les réglages et ce que les autres applis gardent pour elles
page-home-write = Peut le modifier, le déplacer et le supprimer
page-nothing-declared = Cette app ne peut pas demander de fichiers.
page-granted = Fichiers et dossiers qu'elle peut utiliser :
page-none = Rien pour l'instant.
page-row = { $name } ({ $kind ->
    [folder-write] dossier, peut modifier
    [folder-read] dossier, lecture seule
    [file-write] fichier, peut modifier
   *[file-read] fichier, lecture seule
}, { $lifetime ->
    [kept] toujours
   *[session] jusqu'à la fermeture de l'app
})
page-remove = Supprimer
page-add-folder = Ajouter un dossier...
page-remove-all = Tout supprimer
page-close = Fermer
page-error-add = Le dossier n'a pas pu être ajouté.
page-error-rights = La modification a échoué.
page-back = Retour

# The list of all apps and what each may do.
list-title = Autorisations des apps
list-intro = Ce que chaque programme peut faire. Effet immédiat.
list-all = Tous
list-internet = Internet
list-home = Réseau local
list-sound = Son
list-files = Fichiers
list-all-files = Tous les fichiers
list-off = Non
list-fixed = Toujours autorisé
list-allowed = Autorisé
list-denied = Non autorisé
list-toren = { $app } fait partie de Toren.
list-linux = { $app } est un programme Linux.
list-windows = { $app } est un programme Windows.
list-none = Aucun programme ne le demande.
list-choose = Choisissez un programme pour changer ce qu’il peut faire.
list-allow = Autoriser
list-deny = Ne pas autoriser
list-open = Modifier...

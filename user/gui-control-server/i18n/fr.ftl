# status: machine-translated
# Bureau (gui-control-server) : arborescence du menu Démarrer, ADR-0031 section 2.

menu-group-programs = Programmes
menu-group-games = Jeux
menu-group-tools = Outils
menu-group-setup = Installer Toren
menu-group-places = Emplacements
menu-group-settings = Paramètres
menu-group-power = Alimentation

menu-app-terminal = Terminal

menu-place-home = Dossier personnel
menu-place-documents = Documents
menu-place-pictures = Images
menu-place-downloads = Téléchargements
menu-place-music = Musique
menu-place-videos = Vidéos

menu-settings-localisation = Langue et région
menu-settings-localisation-hint = Langue et disposition du clavier
menu-settings-appearance = Apparence
menu-settings-appearance-hint = Thème et couleurs
menu-settings-autohide-off = Masquer barres : non
menu-settings-autohide-on = Masquer barres : oui
menu-settings-autohide-hint = Masquer les barres quand une fenêtre est agrandie
menu-settings-permissions = Autorisations des apps
menu-settings-permissions-hint = Ce que chaque programme peut faire

menu-power-off = Éteindre (P)
menu-power-restart = Redémarrer (R)
menu-power-off-question = Éteindre ?
menu-power-restart-question = Redémarrer ?
menu-power-cancel = Annuler
menu-power-confirm = Confirmer
menu-remove-question = Supprimer ce programme ?
menu-remove-files = Et tout ce que contient son C:
menu-remove-confirm = Supprimer
menu-start-wine = Lancer avec Wine
menu-start-proton = Lancer avec Proton
menu-move-to = Déplacer vers
menu-not-moved = { $app } n’a pas pu être déplacé
dock-pin = Épingler au dock
dock-unpin = Détacher du dock
dock-not-pinned = { $app } n’a pas pu être épinglé
dock-full = Le dock n’a pas de place pour { $app }
dock-close = Fermer la fenêtre
dock-close-all = Fermer ses fenêtres
menu-remove-ask = Supprimer ce programme
menu-proton-question = Obtenir Proton ?
menu-proton-why = Il dessine avec Direct3D
menu-proton-get = Obtenir Proton
menu-open-question = Ouvrir ce type avec
menu-shortcut = Mettre sur le bureau
menu-shortcut-question = Raccourci vers
shortcut-no-program = Le programme de ce raccourci n’est pas installé
shortcut-not-made = Le raccourci vers { $app } n’a pas pu être créé

# Secure attention view (Ctrl+Alt+Del): the letter in brackets is the key.
trusted-reset-appearance = Rétablir le style (T)
trusted-back = Retour au bureau (Esc)
# Files asks for an unlock (ADR-0064): two lines, the button, and what may go wrong.
trusted-unlock-ask = Fichiers veut ouvrir système et données d'apps
trusted-unlock-password = Le mot de passe l'autorise 10 min.
trusted-unlock-words = Vos 24 mots de récupération l'autorisent 10 min.
trusted-unlock-confirm = Autorisé pendant 10 minutes.
trusted-unlock-yes = Autoriser (Entrée)
trusted-unlock-checking = Vérification...
trusted-unlock-caps = Verr. Maj est activé
trusted-unlock-wrong = Mot de passe incorrect
trusted-unlock-wrong-words = Ce ne sont pas les 24 mots. Vérifiez l'orthographe.
trusted-unlock-wait = Trop d'erreurs. Attendez avant de réessayer.
trusted-unlock-gone = Fichiers ne demande plus. Recommencez depuis Fichiers.
trusted-unlock-failed = Échec. Rien n'est déverrouillé.
trusted-protect-ask = Autoriser moins de protection ?
trusted-protect-threads-guard = Machines virtuelles à part, web si possible
trusted-protect-threads-one = Un seul thread par cœur est utilisé
trusted-protect-threads-apart = Deux programmes ne partagent jamais un cœur
trusted-protect-threads-shared = Les programmes peuvent partager un cœur
trusted-protect-barrier-on = La barrière entre programmes est active
trusted-protect-barrier-off = La barrière entre programmes est désactivée
trusted-protect-branches-all = Le système est protégé de tous les programmes
trusted-protect-branches-guard = Système protégé des seuls programmes étrangers
trusted-protect-branches-off = Système non protégé des programmes (Spectre)
trusted-protect-cards-all = Les cartes réseau qui voient toute la mémoire : oui
trusted-protect-cards-shielded = Les cartes réseau qui voient toute la mémoire : non
trusted-protect-confirm = À n'autoriser que si vous l'avez choisi.
trusted-protect-password = Le mot de passe l'autorise.
trusted-protect-words = Vos 24 mots l'autorisent.
trusted-protect-gone = Plus de demande. Recommencez depuis Paramètres.
trusted-protect-failed = Échec. Rien n'est modifié.
# The disk manager has a plan (ADR-0078): the title, which the code follows, and how each line begins.
trusted-plan-disk = Modifier ce disque ? Tapez
trusted-plan-which = Disque
trusted-plan-empty = Tout sera effacé. Partitions :
trusted-plan-delete = Supprimer
trusted-plan-format = Effacer et formater
trusted-plan-new = Nouvelle partition
trusted-plan-repair = Réparer la table des partitions
trusted-plan-hint = C'est définitif. Tapez le code ci-dessus.
trusted-plan-wrong = Ce n'est pas le code ci-dessus.
trusted-plan-gone = Plus de demande. Recommencez depuis Disques.
trusted-plan-failed = Échec. Rien n'est modifié.
trusted-plan-long = Trop de modifications pour l'écran. Faites-en moins.

# Theme preview (ADR-0043): the question, with the seconds left after it.
trusted-trial-question = Garder cette apparence ?
trusted-trial-scale = Garder cette taille ?
trusted-trial-resolution = Garder cette résolution ?
trusted-trial-keep = Garder (Super+K)
trusted-trial-back = Revenir

menu-not-installed = Pas encore installé

# Full-screen indicator (ADR-0024, ADR-0033 section 8).
window-fullscreen-leave = { $app } remplit l'écran : F11 ou Échap pour quitter
window-fullscreen-leave-f11 = { $app } remplit l'écran : F11 pour quitter
# Marker in the title bar of a trusted system dialog (ADR-0024 section 4, ADR-0037).
window-trusted-mark = Système

# Une application a planté (DOS-202). { $app } est son nom dans le menu.
app-stopped-unexpectedly = { $app } s'est arrêté de manière inattendue
window-no-memory = Il n'y a pas assez de mémoire pour une autre fenêtre

linux-app-starting = { $app } démarre
linux-app-slow = { $app } démarre encore. Depuis un disque lent, cela peut prendre des minutes
linux-app-no-window = { $app } s’est terminé sans afficher de fenêtre
linux-app-running = { $app } est déjà en cours d'exécution
linux-app-one-file = { $app } est ouvert et n'accepte pas d'autre fichier. Fermez-le, puis ouvrez le fichier
linux-app-full = { $app } ne peut pas démarrer : il n’y a pas assez de mémoire libre. Fermez d’abord une autre appli
linux-app-gone = { $app } n'est plus installé
linux-app-failed = { $app } n'a pas pu démarrer
linux-file-not-opened = { $app } n’a pas pu être ouvert
linux-file-no-app = Aucune app ici n’ouvre { $app }
linux-app-removed = { $app } est supprimé
linux-app-open = { $app } est ouvert. Fermez-le avant de le supprimer
linux-app-not-removed = { $app } n'a pas pu être supprimé
app-rights-not-changed = Impossible de modifier ce que { $app } peut faire
linux-file-title = Programme Linux inconnu
linux-file-no-program = { $app } n'est pas un programme que ce type d'ordinateur peut exécuter
linux-file-no-wine = { $app } est un programme Windows. Il faut Wine, qui est dans la bibliothèque d'applications
linux-app-no-proton = { $app } dessine avec Direct3D. Il faut Proton, qui est dans la bibliothèque d'applications
app-waits = (en téléchargement)
linux-app-other-engine = { $app } est ouvert. Fermez-le d'abord, puis choisissez avec quoi le lancer
linux-file-first = { $app } démarre bientôt. Son disque C: est créé d’abord, ce qui prend une minute ou plus
linux-file-no-libraries = { $app } a besoin de bibliothèques absentes ici. Elles viennent avec une application de la bibliothèque d'applications

# Les fichiers du système propres à l'utilisateur sont écartés : le bureau n'a pas tenu une minute, deux fois (ADR-0064).
system-files-skipped = Vos fichiers du système ne servent pas : le bureau s'est arrêté deux fois. Voir Système dans Fichiers.
driver-fetched = Toren télécharge un pilote de GitHub. À désactiver dans Paramètres, Pilotes.
programs-coming = Toren télécharge les programmes choisis dès qu’il y a un réseau. Voir Bibliothèque d’applications.

# Toren looks for updates by itself (ADR-0058). { $app } is the version, and then a number of days over 30.
update-found = Toren OS { $app } est disponible. Voir Mises à jour dans Paramètres.
update-blind = Toren n'a pas pu chercher de mise à jour depuis { $app } jours. Voir Mises à jour dans Paramètres.

# The Wi-Fi panel under the tray's network icon. The name of the network comes after wifi-joined and wifi-joining, and under wifi-password.
wifi-no-service = Pas de Wi-Fi sur cet ordinateur
wifi-broken = Le service Wi-Fi ne répond pas
wifi-joined = Connecté à
wifi-joining = Connexion à
wifi-starting = Démarrage du Wi-Fi...
wifi-no-card = Aucune carte Wi-Fi utilisable par Toren
wifi-lost = La connexion a été perdue
wifi-idle = Non connecté
wifi-cable = Le câble réseau est utilisé.
wifi-less-protected = La carte réseau est moins protégée ici.
wifi-searching = Recherche de réseaux...
wifi-none = Aucun réseau à portée
wifi-search = Rechercher
wifi-leave = Déconnecter
wifi-connect = Connecter (Entrée)
wifi-back = Retour (Échap)
wifi-password = Mot de passe pour
wifi-short = 8 à 63 caractères, sans accents
wifi-wrong = Mot de passe incorrect
wifi-not-found = Le réseau est hors de portée
wifi-slow = Pas encore de réponse. Réessayez.
wifi-other = Toren ne gère pas ce type de réseau
wifi-keep = Mémoriser ce réseau (Tab)
wifi-remembered = Toren s'y connectera au démarrage
wifi-readable = Qui prend le disque peut lire le mot de passe
wifi-no-disk = Non mémorisé : Toren tourne sans disque
wifi-full = Non mémorisé : Toren en connaît déjà 16
wifi-not-saved = Non mémorisé : le disque ne répond pas
wifi-row-joined = Connecté
wifi-row-known = Mémorisé
wifi-row-open = Ouvert
wifi-row-other = Impossible

# The panel under the loudspeaker.
volume-title = Son
volume-now = Volume
volume-off = Le son est coupé
volume-none = Aucune carte son utilisable
volume-outputs = Pas encore de son par HDMI
volume-turn-off = Couper le son (Entrée)
volume-turn-on = Activer le son (Entrée)

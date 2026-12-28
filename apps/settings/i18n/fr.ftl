# status: machine-translated
# Paramètres (apps/settings).

settings-title = Paramètres
pages = Pages
appearance = Apparence
theme = Thème
export-hint = Enregistrer couleurs, coins et verre dans un thème.
export = Exporter vers un fichier...
theme-files = Fichiers de thème
exported = Enregistré sous { $name }
error-settings = Le service de paramètres ne répond pas. Réessayez.
error-dialog = Impossible d'ouvrir la boîte de dialogue de fichiers. Réessayez.
error-not-allowed = Cette application ne peut pas demander de fichiers. Vous pouvez l'autoriser dans les autorisations des applications.
error-disk-full = Le disque est plein. Le fichier n'a pas été enregistré.
error-disk-locked = Le disque est verrouillé. Le fichier n'a pas été enregistré.
error-save = Impossible d'enregistrer le fichier.

try-hint = Appuyez sur un thème pour l'essayer 15 secondes.
theme-night = Nuit
theme-day = Jour
theme-high-contrast = Contraste élevé
import = Importer un thème...
import-hint = Ajouter un thème depuis un fichier.
importing = Vérification du fichier de thème...
imported = { $name } est ajouté. Appuyez dessus pour l'essayer.
import-exists = { $name } est déjà enregistré. Rien n'a été modifié.
import-full = Vous avez 8 thèmes enregistrés, le maximum possible. Rien n'a été ajouté.
import-invalid = Ce fichier n'est pas un thème valide. Rien n'a été ajouté.
import-contrast = Les textes de ce thème seraient trop difficiles à lire. Rien n'a été ajouté.
import-reserved = Ce thème utilise une couleur réservée aux dialogues du système. Rien n'a été ajouté.
import-too-large = Ce fichier est trop volumineux pour un thème. Rien n'a été ajouté.
import-unreadable = Impossible de lire le fichier. Rien n'a été ajouté.
import-failed = Impossible d'ajouter le thème. Réessayez.
try-shown = Essai de { $name }. Répondez en haut de l'écran pour le garder.
try-missing = { $name } n'est plus enregistré.
try-unusable = { $name } est endommagé et ne peut pas être utilisé.
try-failed = Impossible d'afficher { $name }. Réessayez.

display = Écran
scale-hint = La taille des textes, des boutons et des fenêtres :
scale-automatic = Automatique
scale-automatic-hint = Automatique choisit la taille selon le nombre de pixels et les dimensions de votre écran.
resolution = Pixels à dessiner :
resolution-hint = Toren agrandit l'image à tout l'écran. Le mode de l'écran ne change pas. La moitié est la plus rapide.
display-trial = Votre choix s'affiche aussitôt. Confirmez-le en haut de l'écran, sinon l'ancien revient après 15 secondes.
display-failed = La modification a échoué. Réessayez.

logs = Journaux
logs-hint = Les journaux indiquent ce que le système et ses programmes ont fait. Ils aident à trouver les erreurs.
hardware-log = Noter ce que fait le matériel
hardware-log-hint = Votre choix est conservé après un redémarrage quand Toren est installé sur un disque.
hardware-log-failed = Le journal du matériel n'a pas pu être activé ou désactivé. Réessayez.
hardware-log-not-kept = Le choix s'applique maintenant, mais il n'a pas pu être enregistré pour le prochain démarrage.
logs-save-hint = Enregistrer les journaux sur une clé USB avec une partition nommée TOREN-LOGS. Le fichier n'est pas chiffré.
logs-save-warning = Une souris ou un clavier USB ne répond pas pendant l'enregistrement, en général quelques secondes.
logs-save = Enregistrer les journaux
logs-saving = Enregistrement des journaux. Laissez la clé USB branchée...
logs-saved = Enregistré sur la clé USB sous { $name }
logs-no-stick = Aucune clé USB n'a de partition nommée TOREN-LOGS. Rien n'a été enregistré.
logs-two-sticks = Plusieurs partitions sont nommées TOREN-LOGS. N'en laissez qu'une et réessayez.
logs-stick-unusable = La clé USB n'a pas pu être utilisée. Réessayez ou prenez-en une autre.
logs-stick-silent = La clé USB n'a pas répondu à temps. Réessayez ou prenez-en une autre.
logs-busy = Les journaux sont déjà en cours d'enregistrement.
logs-usb-off = L'USB est désactivé pour ce démarrage de Toren. Rien n'a été enregistré.
logs-not-saved = Les journaux n'ont pas pu être enregistrés. Réessayez.
logs-no-answer = Le service des journaux ne répond pas. Réessayez.

time = Date et heure
city-search = Tapez pour chercher une ville ou un pays : { $text }|
cities = Villes
no-city = Aucune ville ne correspond. Essayez une autre ville du même fuseau.
use-city = Utiliser cette ville
time-zone-saved = Toren affiche maintenant l'heure de { $name }.
time-not-saved = Le choix n'a pas pu être enregistré. Réessayez.
more-options = Plus d'options
hardware-clock = L'horloge de cet ordinateur est à l'heure locale
hardware-clock-hint = À choisir si vous utilisez aussi Windows ici. Cela ne compte que tant que Toren n'a pas l'heure du réseau.

language-and-keyboard = Langue et clavier
language-hint = La langue des textes de Toren :
keyboard-hint = La disposition du clavier :
keyboard-us = Anglais (US)
keyboard-swedish = Suédois
keyboard-try = Tapez pour essayer le clavier : { $text }|
language-kept = Vos choix sont conservés après un redémarrage si Toren est installé sur un disque.
keyboard-password = Sur un disque installé, vos choix valent aussi là où vous tapez son mot de passe au démarrage.
language-not-saved = Le choix n'a pas pu être enregistré. Réessayez.

network = Réseau
network-hint = Toren sépare le pilote d'une carte réseau de tout le reste. Pour tenir aussi la carte elle-même à l'écart de la mémoire de Toren, l'ordinateur a besoin d'une IOMMU.
network-cards = Utiliser une carte que cet ordinateur ne peut pas isoler
network-risk = Cela donne le Wi-Fi et le câble sans IOMMU en service. Mais qui prend le contrôle du pilote ou de la carte, par exemple par Wi-Fi, peut alors lire et modifier tout ce qui est sur l'ordinateur.
network-off = Sinon, une telle carte n'est pas utilisée, mais un adaptateur réseau USB fonctionne. Une carte bien isolée est toujours utilisée.
network-not-installed = Toren n'a pas démarré depuis un disque où il est installé : le choix ne peut pas être enregistré ici. Sur la ligne de démarrage, cards=shielded fait la même chose.
network-saved = Enregistré. Cela s'applique au prochain démarrage.
network-not-saved = Le choix n'a pas pu être enregistré. Réessayez.

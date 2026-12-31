# status: machine-translated
# Der vertrauenswürdige Dateidialog (apps/powerbox, ADR-0037).

open-title = Datei öffnen: { $app }
save-title = Datei speichern: { $app }
folder-title = Ordner wählen: { $app }
open-hint = Wählen Sie eine Datei zum Öffnen.
open-write-hint = Wählen Sie eine Datei zum Öffnen. Die App kann sie ändern.
save-hint = Wählen Sie einen Ordner und geben Sie einen Namen zum Speichern ein.
folder-hint = Wählen Sie einen Ordner für die App.
folder-write-warning = Die App kann alles in { $folder } sehen und ändern.
folder-read-warning = Die App kann alles in { $folder } sehen.
up = Nach oben
cancel = Abbrechen
open = Öffnen
save = Speichern
choose-folder = Diesen Ordner wählen
entry-folder = { $name }/
file-name = Dateiname: { $name }
filter = Angezeigt: { $label } ({ $extensions })
empty-folder = Dieser Ordner ist leer.
error-list = Dieser Ordner kann nicht geöffnet werden.
error-name = Geben Sie einen gültigen Dateinamen ein.
more-above = { $count } weitere oben
more-below = { $count } weitere unten

keep-file = { $app } diese Datei später wieder öffnen lassen
keep-folder = { $app } in { $folder } immer erlauben
read-only = Schreibgeschützt: Die App kann sie nicht ändern

start-title = Unbekanntes Programm starten?
start-question = „{ $name }“ starten?
start-from = Es kommt nicht aus der App-Bibliothek.
start-locked = Es läuft eingesperrt: ohne Netz und ohne Ihre Dateien.
start-folder = Was es speichert, wird vor dem nächsten Start gelöscht.
start-windows = Es läuft in Wine: mit Internet, aber ohne Ihre Dateien.
start-windows-folder = Es bekommt ein eigenes Laufwerk C:, das andere nicht sehen.
start = Starten

# The question when an installed app tries to reach the home network.
home-title = Dein Heimnetz erreichen?
home-app = „{ $name }“
home-question = möchte ein Gerät in deinem Heimnetz erreichen.
home-what = Dort sind dein Router, Drucker und Geräte von anderen.
home-later = Mit dem Schloss oben am Bildschirm kannst du das ändern.
home-allow = Erlauben
home-deny = Nicht erlauben

page-title = Berechtigungen: { $app }
page-intro = Was { $app } darf. Änderungen gelten sofort.
page-internet = Darf das Internet verwenden
page-network = Darf andere Geräte in deinem Heimnetz erreichen
page-sound = Darf Ton abspielen
page-all-files = Darf alle deine Dateien verwenden: sehen, ändern und löschen
page-not-all = Nie Einstellungen, gespeicherte Passwörter oder was andere Apps speichern.
page-graphics = Zeichnet mit:
page-graphics-automatic = Automatisch
page-graphics-always = Grafikkarte
page-graphics-never = Prozessor
page-graphics-card = Ab dem nächsten Start zeichnet es mit der Grafikkarte.
page-graphics-fetch = Es zeichnet mit der Grafikkarte, sobald die App-Bibliothek es aktualisiert hat.
page-graphics-processor = Ab dem nächsten Start zeichnet es mit dem Prozessor.
page-no-camera = Kamera und Mikrofon: Toren kann sie noch nicht verwenden.
page-files = Darf das Öffnen und Speichern von Dateien anfragen
page-write = Darf geöffnete Dateien und Ordner ändern
page-home = Darf alles in deinem persönlichen Ordner und die Dateien des Systems sehen, außer Einstellungen und was andere Apps für sich speichern
page-home-write = Darf es ändern, verschieben und löschen
page-nothing-declared = Diese App kann keine Dateien anfragen.
page-granted = Dateien und Ordner, die sie verwenden darf:
page-none = Noch nichts.
page-row = { $name } ({ $kind ->
    [folder-write] Ordner, darf ändern
    [folder-read] Ordner, nur lesen
    [file-write] Datei, darf ändern
   *[file-read] Datei, nur lesen
}, { $lifetime ->
    [kept] immer
   *[session] bis die App schließt
})
page-remove = Entfernen
page-add-folder = Ordner hinzufügen...
page-remove-all = Alle entfernen
page-close = Schließen
page-error-add = Der Ordner konnte nicht hinzugefügt werden.
page-error-rights = Das konnte nicht geändert werden.
page-back = Zurück

# The list of all apps and what each may do.
list-title = App-Berechtigungen
list-intro = Was jedes Programm darf. Änderungen gelten sofort.
list-all = Alle Programme
list-internet = Internet
list-home = Heimnetz
list-sound = Ton
list-files = Dateien
list-all-files = Alle Dateien
list-off = Aus
list-fixed = Immer erlaubt
list-allowed = Erlaubt
list-denied = Nicht erlaubt
list-toren = { $app } ist ein Teil von Toren.
list-linux = { $app } ist ein Linux-Programm.
list-windows = { $app } ist ein Windows-Programm.
list-none = Kein Programm fragt danach.
list-choose = Wähle ein Programm, um zu ändern, was es darf.
list-allow = Erlauben
list-deny = Nicht erlauben
list-open = Ändern...

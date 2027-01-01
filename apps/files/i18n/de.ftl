# status: machine-translated
# Dateien (apps/files, ADR-0045).

files-title = Dateien

back = Zurück
forward = Vorwärts
up = Nach oben
refresh = Aktualisieren
menu = Menü

new-folder = Neuer Ordner
new-document = Neues Textdokument
new-shortcut = Neue Programmverknüpfung
open = Öffnen
show-in-files = In Dateien zeigen
open-with = Öffnen mit…
start-file = Eingesperrt starten…
start-windows = Starten…
rename = Umbenennen
cut = Ausschneiden
copy = Kopieren
paste = Einfügen
remove = Löschen
create = Erstellen
cancel = Abbrechen
stop = Anhalten

keys-rename = F2
keys-refresh = F5
keys-cut = Strg+X
keys-copy = Strg+C
keys-paste = Strg+V
keys-remove = Entf
keys-new-folder = Strg+Umschalt+N

places = Orte
place-home = Persönlicher Ordner
place-desktop = Schreibtisch
place-documents = Dokumente
place-pictures = Bilder
place-downloads = Downloads
place-music = Musik
place-videos = Videos
place-system = System
place-network = Netzwerk
network-later = Toren hat noch kein Netzwerk
network-later-help = Freigegebene Ordner werden hier angezeigt.

contents = Inhalt des Ordners
name = Name
modified = Geändert
kind = Typ
size = Größe
ascending = Niedrigste zuerst
descending = Höchste zuerst

kind-folder = Ordner
kind-file = Datei
kind-typed = { $type }-Datei
kind-link = Verknüpfung
kind-shortcut = Programmverknüpfung
size-bytes = { $n } B
size-kb = { $n } KB
size-mb = { $n } MB
size-gb = { $n } GB

items = { $n ->
    [one] 1 Element
   *[other] { $n } Elemente
}
empty = Dieser Ordner ist leer.
new-folder-name = Name des neuen Ordners: { $name }|
new-document-name = Name des neuen Textdokuments: { $name }|
rename-to = Neuer Name: { $name }|
remove-file = „{ $name }“ endgültig löschen?
remove-folder = „{ $name }“ mit gesamtem Inhalt endgültig löschen?
copying = Kopieren… { $n } fertig
removing = Löschen… { $n } fertig
stopped = Angehalten. Was fertig war, bleibt.
cut-done = „{ $name }“ wird beim Einfügen verschoben.
copy-done = „{ $name }“ wird beim Einfügen kopiert.
links-skipped = Kopiert, aber ohne { $n ->
    [one] eine Verknüpfung
   *[other] { $n } Verknüpfungen
}.
no-app = Noch keine App kann „{ $name }“ öffnen.
not-opened = „{ $name }“ konnte nicht geöffnet werden.
no-choice = Die Programmauswahl kann jetzt nicht geöffnet werden.
link-closed = Das ist eine Verknüpfung eines Linux-Programms. Dateien folgt keinen Verknüpfungen.

error-not-found = Es ist nicht mehr da.
error-denied = Das ist hier nicht erlaubt.
error-no-space = Der Datenträger ist voll.
error-exists = Dieser Name ist hier schon vergeben.
error-name = Ein Name darf kein / enthalten und nicht länger als 255 Byte sein.
error-into-itself = Ein Ordner kann nicht in sich selbst gelegt werden.
error-busy = Der Datenträger ist beschäftigt. Versuchen Sie es erneut.
error-failed = Das hat nicht geklappt.

opening = Ihre Dateien werden geöffnet…
access-off = Dateien darf Ihre Dateien nicht sehen
access-off-help = Schalten Sie es im Apps-Menü unter App-Berechtigungen ein.
access-none = Ihre Dateien sind gerade nicht erreichbar
try-again = Erneut versuchen

place-trash = Papierkorb
restore = Wiederherstellen
remove-for-good = Endgültig löschen
empty-trash = Papierkorb leeren
trash-contents = Inhalt des Papierkorbs
removed = Gelöscht
was-in = War in
trashed = „{ $name }“ liegt im Papierkorb.
trash-no-space = Der Datenträger ist voll. Umschalt+Entf löscht ohne den Papierkorb.
restored = „{ $name }“ ist wieder in { $folder }.
restored-home = „{ $name }“ ist wieder im persönlichen Ordner.
restore-first = Zuerst wiederherstellen, dann öffnen.
trash-is-empty = Der Papierkorb ist leer.
empty-question = { $n ->
    [one] Das einzige Element
   *[other] Alle { $n } Elemente
} im Papierkorb endgültig löschen?

system-items = { $n ->
    [one] 1 Objekt
   *[other] { $n } Objekte
}. Hier können Sie nur ansehen, nichts ändern.
system-empty = Nichts anzuzeigen. Einstellungen und Passwörter stehen hier nie.
system-only-look = Sie können das System hier ansehen, aber nicht ändern.
system-closed = Das System kann gerade nicht angezeigt werden.

# Changing files of the system, after an unlock (ADR-0064).
system-unlock = Systemdateien ändern…
system-waits = Drücken Sie Strg+Alt+Entf und antworten Sie dort. Kein Programm kann dort mitlesen.
system-open = Noch { $n } Min. entsperrt. Kopieren Sie eine eigene Datei und ersetzen Sie damit eine in system/assets.
system-locked-again = Das System ist wieder gesperrt.
system-only-replace = Dateien in system/assets können ersetzt werden. Sonst ist im System nichts änderbar.
replace = Ersetzen
restore-original = Original wiederherstellen
lock-now = Jetzt sperren
replaced = „{ $name }“ ist jetzt Ihre eigene Datei. Das Original bleibt erhalten.
replaced-logo = „{ $name }“ ist jetzt Ihre eigene Datei. Sie wird auf einem eigenen Hintergrundbild gezeigt.
original-back = „{ $name }“ ist wieder das Original.
kind-own = Eigene
kind-own-aside = Eigene, unbenutzt
error-too-large = Die Datei ist dafür zu groß.
undo-changes = Rückgängig machen…
go-back = Zurückgehen
states = In den Änderungen an Systemdateien zurückgehen zu:
state-at = Wie es { $time } war
state-original = Das System, wie es mit Toren kam
states-help = Ihre Dateien im Persönlichen Ordner bleiben unberührt.
undo-all-question = Wieder das Original jeder Systemdatei verwenden?
undo-question = Zurück zum Stand von { $time }?
undo-later-question = Zurück zum Stand von { $time }? Spätere Stände gehen verloren.
undone = Ihre Systemdateien sind wieder auf dem Stand von { $time }.
undone-all = Jede Systemdatei ist wieder das Original.
use-again = Wieder verwenden
used-again = Ihre eigenen Systemdateien werden ab dem nächsten Start wieder verwendet.
system-skipped = Ihre eigenen Systemdateien sind außer Gebrauch: Der Desktop endete damit zweimal früh.

# The apps' private data, after the same unlock (ADR-0045 section 10).
place-apps = App-Daten
apps-closed = Hier liegt, was Ihre Apps gespeichert haben
apps-closed-help = Das können Passwörter und Cookies sein. Es öffnet sich erst nach Strg+Alt+Entf.
apps-unlock = App-Daten öffnen…
apps-open = Noch { $n } Min. entsperrt. Änderungen hier können eine App beschädigen.
apps-copy-first = Kopieren Sie „{ $name }“ zuerst in einen eigenen Ordner, und öffnen Sie es dort.
apps-empty = Noch hat keine App etwas gespeichert.

# The desktop itself, which Files draws (ADR-0081).
desktop-contents = Der Schreibtisch
more-entries = { $n } weitere…

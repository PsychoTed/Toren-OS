# status: machine-translated
# Dateien (apps/files, ADR-0045).

files-title = Dateien

back = Zurück
forward = Vorwärts
up = Nach oben
refresh = Aktualisieren

new-folder = Neuer Ordner
rename = Umbenennen
cut = Ausschneiden
copy = Kopieren
paste = Einfügen
remove = Löschen
create = Erstellen
cancel = Abbrechen
stop = Anhalten

places = Orte
place-home = Persönlicher Ordner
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

# status: machine-translated
# Desktop (gui-control-server): Baum des Startmenüs, ADR-0031 Abschnitt 2.

menu-group-programs = Programme
menu-group-games = Spiele
menu-group-tools = Werkzeuge
menu-group-setup = Toren installieren
menu-group-places = Orte
menu-group-settings = Einstellungen
menu-group-power = Energie

menu-app-terminal = Terminal

menu-place-home = Persönlicher Ordner
menu-place-documents = Dokumente
menu-place-pictures = Bilder
menu-place-downloads = Downloads
menu-place-music = Musik
menu-place-videos = Videos

menu-settings-localisation = Sprache und Region
menu-settings-localisation-hint = Sprache und Tastaturbelegung
menu-settings-appearance = Darstellung
menu-settings-appearance-hint = Design und Farben
menu-settings-autohide-off = Leisten weg: aus
menu-settings-autohide-on = Leisten weg: an
menu-settings-autohide-hint = Leisten ausblenden, solange ein Fenster maximiert ist
menu-settings-permissions = App-Berechtigungen
menu-settings-permissions-hint = Was jedes Programm darf

menu-power-off = Ausschalten (P)
menu-power-restart = Neu starten (R)
menu-power-off-question = Ausschalten?
menu-power-restart-question = Neu starten?
menu-power-cancel = Abbrechen
menu-power-confirm = Bestätigen
menu-remove-question = Programm entfernen?
menu-remove-files = Auch alles auf seinem C:
menu-remove-confirm = Entfernen
menu-start-wine = Mit Wine starten
menu-start-proton = Mit Proton starten
menu-move-to = Verschieben nach
menu-not-moved = { $app } konnte nicht verschoben werden
dock-pin = An das Dock anheften
dock-unpin = Vom Dock lösen
dock-not-pinned = { $app } konnte nicht angeheftet werden
dock-full = Im Dock ist kein Platz für { $app }
dock-close = Fenster schließen
dock-close-all = Alle Fenster schließen
menu-remove-ask = Programm entfernen
menu-proton-question = Proton holen?
menu-proton-why = Es zeichnet mit Direct3D
menu-proton-get = Proton holen
menu-open-question = Dateityp öffnen mit
menu-shortcut = Auf den Desktop legen
menu-shortcut-question = Verknüpfung mit
shortcut-no-program = Das Programm dieser Verknüpfung ist nicht installiert
shortcut-not-made = Verknüpfung mit { $app } konnte nicht erstellt werden

# Secure attention view (Ctrl+Alt+Del): the letter in brackets is the key.
trusted-reset-appearance = Design zurücksetzen (T)
trusted-back = Zum Desktop (Esc)
# Files asks for an unlock (ADR-0064): two lines, the button, and what may go wrong.
trusted-unlock-ask = Dateien möchte System und App-Daten öffnen
trusted-unlock-password = Das Passwort erlaubt es 10 Minuten.
trusted-unlock-words = Ihre 24 Wiederherstellungswörter erlauben es 10 Minuten.
trusted-unlock-confirm = Dies erlaubt es 10 Minuten.
trusted-unlock-yes = Erlauben (Enter)
trusted-unlock-checking = Wird geprüft...
trusted-unlock-caps = Caps Lock ist an
trusted-unlock-wrong = Falsches Passwort
trusted-unlock-wrong-words = Das sind nicht die 24 Wörter. Schreibung prüfen.
trusted-unlock-wait = Zu viele falsche Passwörter. Bitte warten.
trusted-unlock-gone = Dateien fragt nicht mehr. Dort neu beginnen.
trusted-unlock-failed = Das ging nicht. Nichts ist freigegeben.
trusted-protect-ask = Weniger Schutz erlauben?
trusted-protect-threads-guard = VMs getrennt, Webseiten bei genügend Kernen
trusted-protect-threads-one = Nur ein Thread jedes Kerns wird genutzt
trusted-protect-threads-apart = Zwei Programme teilen nie gleichzeitig einen Kern
trusted-protect-threads-shared = Programme dürfen gleichzeitig einen Kern teilen
trusted-protect-barrier-on = Die Sperre zwischen Programmen ist an
trusted-protect-barrier-off = Die Sperre zwischen Programmen wird ausgeschaltet
trusted-protect-branches-all = Das System ist vor allen Programmen geschützt
trusted-protect-branches-guard = Das System ist nur vor fremden Programmen geschützt
trusted-protect-branches-off = Das System ist vor Programmen ungeschützt (Spectre)
trusted-protect-cards-all = Netzwerkkarten mit Zugriff auf allen Speicher: ja
trusted-protect-cards-shielded = Netzwerkkarten mit Zugriff auf allen Speicher: nein
trusted-protect-confirm = Nur erlauben, wenn selbst gewählt.
trusted-protect-password = Das Passwort erlaubt es.
trusted-protect-words = Die 24 Wörter erlauben es.
trusted-protect-gone = Niemand fragt mehr. In Einstellungen neu beginnen.
trusted-protect-failed = Das ging nicht. Nichts ist geändert.
# The disk manager has a plan (ADR-0078): the title, which the code follows, and how each line begins.
trusted-plan-disk = Datenträger ändern? Code:
trusted-plan-which = Datenträger
trusted-plan-empty = Alles wird gelöscht. Partitionen:
trusted-plan-delete = Löschen
trusted-plan-format = Löschen und formatieren
trusted-plan-new = Neue Partition
trusted-plan-repair = Partitionstabelle reparieren
trusted-plan-hint = Nicht umkehrbar. Geben Sie den Code oben ein.
trusted-plan-wrong = Das ist nicht der Code oben.
trusted-plan-gone = Niemand fragt mehr. In Datenträger neu beginnen.
trusted-plan-failed = Das ging nicht. Nichts ist geändert.
trusted-plan-long = Zu viele Änderungen für den Bildschirm. Bitte weniger.

# Theme preview (ADR-0043): the question, with the seconds left after it.
trusted-trial-question = Dieses Aussehen behalten?
trusted-trial-scale = Diese Größe behalten?
trusted-trial-resolution = Diese Auflösung behalten?
trusted-trial-keep = Behalten (Super+K)
trusted-trial-back = Zurück

menu-not-installed = Noch nicht installiert

# Full-screen indicator (ADR-0024, ADR-0033 section 8).
window-fullscreen-leave = { $app } füllt den Bildschirm: F11 oder Esc zum Beenden
window-fullscreen-leave-f11 = { $app } füllt den Bildschirm: F11 zum Beenden
# Marker in the title bar of a trusted system dialog (ADR-0024 section 4, ADR-0037).
window-trusted-mark = System

# Eine App ist abgestürzt (DOS-202). { $app } ist ihr Name im Menü.
app-stopped-unexpectedly = { $app } wurde unerwartet beendet
window-no-memory = Es ist nicht genug Speicher für ein weiteres Fenster vorhanden

linux-app-starting = { $app } wird gestartet
linux-app-slow = { $app } wird noch gestartet. Von einem langsamen Datenträger kann das Minuten dauern
linux-app-no-window = { $app } wurde beendet, ohne ein Fenster zu zeigen
linux-app-running = { $app } läuft bereits
linux-app-one-file = { $app } ist offen und nimmt keine weiteren Dateien an. Erst schließen, dann die Datei öffnen
linux-app-full = { $app } kann nicht starten: Es ist zu wenig Speicher frei. Schließen Sie zuerst eine andere App
linux-app-gone = { $app } ist nicht mehr installiert
linux-app-failed = { $app } konnte nicht gestartet werden
linux-file-not-opened = { $app } konnte nicht geöffnet werden
linux-file-no-app = Keine App hier öffnet { $app }
linux-app-removed = { $app } ist entfernt
linux-app-open = { $app } ist offen. Vor dem Entfernen schließen
linux-app-not-removed = { $app } konnte nicht entfernt werden
app-rights-not-changed = Was { $app } darf, konnte nicht geändert werden
linux-file-title = Unbekanntes Linux-Programm
linux-file-no-program = { $app } ist kein Programm, das diese Art Computer ausführen kann
linux-file-no-wine = { $app } ist ein Windows-Programm. Dafür braucht es Wine aus der App-Bibliothek
linux-app-no-proton = { $app } zeichnet mit Direct3D. Dafür braucht es Proton aus der App-Bibliothek
app-waits = (wird geladen)
linux-app-other-engine = { $app } ist offen. Erst schließen, dann wählen, womit es startet
linux-file-first = { $app } startet gleich. Zuerst wird das Laufwerk C: angelegt, das dauert eine Minute oder länger
linux-file-no-libraries = { $app } braucht Bibliotheken, die hier fehlen. Sie kommen mit einer App aus der App-Bibliothek

# Die eigenen Systemdateien werden weggelassen: Der Desktop hielt damit zweimal keine Minute (ADR-0064).
system-files-skipped = Ihre eigenen Systemdateien sind außer Gebrauch: Der Desktop endete zweimal. Siehe System in Dateien.
driver-fetched = Toren lädt einen Treiber von GitHub. Abschalten: Einstellungen, Treiber.
programs-coming = Toren lädt die gewählten Programme, sobald es ein Netzwerk gibt. Siehe App-Bibliothek.

# Toren looks for updates by itself (ADR-0058). { $app } is the version, and then a number of days over 30.
update-found = Toren OS { $app } ist verfügbar. Siehe Updates in Einstellungen.
update-blind = Toren konnte seit { $app } Tagen nicht nach Updates suchen. Siehe Updates in Einstellungen.

# The Wi-Fi panel under the tray's network icon. The name of the network comes after wifi-joined and wifi-joining, and under wifi-password.
wifi-no-service = WLAN gibt es auf diesem Computer nicht
wifi-broken = Der WLAN-Dienst antwortet nicht
wifi-joined = Verbunden mit
wifi-joining = Verbinden mit
wifi-starting = WLAN startet...
wifi-no-card = Keine WLAN-Karte, die Toren nutzen kann
wifi-lost = Die Verbindung ging verloren
wifi-idle = Nicht verbunden
wifi-cable = Das Netzwerkkabel wird benutzt.
wifi-less-protected = Die Netzwerkkarte ist hier weniger geschützt.
wifi-searching = Netzwerke werden gesucht...
wifi-none = Keine Netzwerke in Reichweite
wifi-search = Erneut suchen
wifi-leave = Trennen
wifi-connect = Verbinden (Enter)
wifi-back = Zurück (Esc)
wifi-password = Passwort für
wifi-short = 8 bis 63 Zeichen, ohne Umlaute
wifi-wrong = Falsches Passwort
wifi-not-found = Das Netzwerk ist außer Reichweite
wifi-slow = Noch keine Antwort. Erneut versuchen.
wifi-other = Toren kann sich bei dieser Art nicht anmelden
wifi-keep = Dieses Netzwerk merken (Tab)
wifi-remembered = Toren verbindet sich nach dem Start selbst
wifi-readable = Wer die Platte nimmt, kann das Passwort lesen
wifi-no-disk = Nicht gemerkt: Toren läuft ohne Platte
wifi-full = Nicht gemerkt: Toren kennt schon 16
wifi-not-saved = Nicht gemerkt: die Platte antwortet nicht
wifi-row-joined = Verbunden
wifi-row-known = Gemerkt
wifi-row-open = Offen
wifi-row-other = Geht nicht

# The panel under the loudspeaker.
volume-title = Ton
volume-now = Lautstärke
volume-off = Der Ton ist aus
volume-none = Kein nutzbares Tongerät
volume-outputs = Noch kein Ton über HDMI
volume-turn-off = Ton ausschalten (Enter)
volume-turn-on = Ton einschalten (Enter)

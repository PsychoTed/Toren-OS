# status: machine-translated
# Einstellungen (apps/settings).

settings-title = Einstellungen
pages = Seiten
appearance = Darstellung
theme = Design
export-hint = Farben, Ecken und Glas als Designdatei speichern.
export = In eine Datei exportieren...
theme-files = Designdateien
exported = Gespeichert als { $name }
error-settings = Der Einstellungsdienst antwortet nicht. Versuchen Sie es erneut.
error-dialog = Der Dateidialog konnte nicht geöffnet werden. Versuchen Sie es erneut.
error-not-allowed = Diese App darf nicht nach Dateien fragen. Sie können es unter App-Berechtigungen erlauben.
error-disk-full = Der Datenträger ist voll. Die Datei wurde nicht gespeichert.
error-disk-locked = Der Datenträger ist gesperrt. Die Datei wurde nicht gespeichert.
error-save = Die Datei konnte nicht gespeichert werden.

try-hint = Drücken Sie auf ein Design, um es 15 Sekunden zu testen.
theme-night = Nacht
theme-day = Tag
theme-high-contrast = Hoher Kontrast
import = Design importieren...
import-hint = Ein Design aus einer Datei hinzufügen.
importing = Die Designdatei wird geprüft...
imported = { $name } wurde hinzugefügt. Drücken Sie darauf, um es zu testen.
import-exists = { $name } ist bereits gespeichert. Nichts wurde geändert.
import-full = Sie haben 8 gespeicherte Designs, mehr passen nicht. Nichts wurde hinzugefügt.
import-invalid = Diese Datei ist kein gültiges Design. Nichts wurde hinzugefügt.
import-contrast = Die Texte dieses Designs wären zu schwer lesbar. Nichts wurde hinzugefügt.
import-reserved = Dieses Design nutzt eine Farbe, die Systemdialogen vorbehalten ist. Nichts wurde hinzugefügt.
import-too-large = Diese Datei ist zu groß für ein Design. Nichts wurde hinzugefügt.
import-unreadable = Die Datei konnte nicht gelesen werden. Nichts wurde hinzugefügt.
import-failed = Das Design konnte nicht hinzugefügt werden. Versuchen Sie es erneut.
try-shown = { $name } wird getestet. Antworten Sie oben auf dem Bildschirm, um es zu behalten.
try-missing = { $name } ist nicht mehr gespeichert.
try-unusable = { $name } ist beschädigt und kann nicht verwendet werden.
try-failed = { $name } konnte nicht angezeigt werden. Versuchen Sie es erneut.

display = Bildschirm
scale-hint = Die Größe von Texten, Schaltflächen und Fenstern:
scale-automatic = Automatisch
scale-automatic-hint = Automatisch wählt die Größe danach, wie viele Pixel Ihr Bildschirm hat und wie groß er ist.
resolution = Zu zeichnende Bildpunkte:
resolution-hint = Toren vergrößert das Bild auf den ganzen Bildschirm. Dessen Modus bleibt gleich. Die Hälfte ist am schnellsten.
display-trial = Ihre Auswahl ist sofort zu sehen. Bestätigen Sie sie oben am Bildschirm, sonst gilt nach 15 Sekunden die alte.
display-failed = Das ließ sich nicht ändern. Versuchen Sie es noch einmal.

logs = Protokolle
logs-hint = Die Protokolle zeigen, was System und Programme getan haben. Sie helfen, Fehler zu finden.
hardware-log = Aufzeichnen, was die Hardware tut
hardware-log-hint = Die Auswahl bleibt nach einem Neustart erhalten, wenn Toren auf einer Festplatte installiert ist.
hardware-log-failed = Das Hardwareprotokoll konnte nicht ein- oder ausgeschaltet werden. Versuchen Sie es erneut.
hardware-log-not-kept = Das gilt jetzt, aber die Auswahl konnte nicht für den nächsten Start gespeichert werden.
logs-save-hint = Alle Protokolle auf einem USB-Stick mit einer Partition namens TOREN-LOGS speichern. Die Datei ist unverschlüsselt.
logs-save-warning = Eine USB-Maus oder USB-Tastatur reagiert während des Speicherns nicht, meist einige Sekunden lang.
logs-save = Protokolle speichern
logs-saving = Protokolle werden gespeichert. Lassen Sie den USB-Stick eingesteckt...
logs-saved = Auf dem USB-Stick gespeichert als { $name }
logs-no-stick = Kein USB-Stick hat eine Partition mit dem Namen TOREN-LOGS. Es wurde nichts gespeichert.
logs-two-sticks = Mehr als eine Partition heißt TOREN-LOGS. Lassen Sie eine eingesteckt und versuchen Sie es erneut.
logs-stick-unusable = Der USB-Stick konnte nicht verwendet werden. Versuchen Sie es erneut oder nehmen Sie einen anderen.
logs-stick-silent = Der USB-Stick hat nicht rechtzeitig geantwortet. Versuchen Sie es erneut oder nehmen Sie einen anderen.
logs-busy = Die Protokolle werden bereits gespeichert.
logs-usb-off = USB ist bei diesem Start von Toren ausgeschaltet. Es wurde nichts gespeichert.
logs-not-saved = Die Protokolle konnten nicht gespeichert werden. Versuchen Sie es erneut.
logs-no-answer = Der Protokolldienst antwortet nicht. Versuchen Sie es erneut.

time = Datum und Uhrzeit
city-search = Tippen, um Stadt oder Land zu suchen: { $text }|
cities = Städte
no-city = Keine Stadt passt. Versuchen Sie eine andere Stadt in derselben Zeitzone.
use-city = Diese Stadt verwenden
time-zone-saved = Toren zeigt jetzt die Zeit in { $name }.
time-not-saved = Die Auswahl konnte nicht gespeichert werden. Versuchen Sie es erneut.
more-options = Weitere Optionen
hardware-clock = Die eigene Uhr dieses Computers zeigt Ortszeit
hardware-clock-hint = Wählen Sie dies, wenn hier auch Windows läuft. Es zählt nur, bis Toren die Zeit aus dem Netz hat.

language-and-keyboard = Sprache und Tastatur
language-hint = Die Sprache der Texte in Toren:
keyboard-hint = Die Tastaturbelegung:
keyboard-us = US-Englisch
keyboard-swedish = Schwedisch
keyboard-try = Tippen, um die Tastatur zu testen: { $text }|
language-kept = Ihre Auswahl bleibt nach einem Neustart erhalten, wenn Toren auf einer Festplatte installiert ist.
keyboard-password = Auf einer installierten Festplatte gilt die Auswahl auch beim Start, wenn Sie das Passwort eingeben.
language-not-saved = Die Auswahl konnte nicht gespeichert werden. Versuchen Sie es erneut.

network = Netzwerk
network-hint = Toren hält den Treiber einer Netzwerkkarte von allem anderen getrennt. Um auch die Karte selbst von Torens Speicher fernzuhalten, braucht der Computer eine IOMMU.
network-cards = Karten nutzen, die dieser Computer nicht abschirmen kann
network-risk = Das ermöglicht WLAN und Kabel auf Computern ohne funktionierende IOMMU. Wer aber den Treiber oder die Karte übernimmt, etwa über WLAN, kann dann alles auf dem Computer lesen und ändern.
network-off = Sonst wird eine solche Karte nicht genutzt, ein USB-Netzwerkadapter geht trotzdem. Eine voll abgeschirmte Karte wird immer genutzt.
network-not-installed = Toren wurde nicht von einer Festplatte gestartet, auf der es installiert ist. Die Auswahl lässt sich hier nicht speichern. In der Startzeile bewirkt cards=shielded dasselbe.
network-saved = Gespeichert. Es gilt ab dem nächsten Start.
network-not-saved = Die Auswahl konnte nicht gespeichert werden. Versuchen Sie es erneut.

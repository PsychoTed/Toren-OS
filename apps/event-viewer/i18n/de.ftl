# Ereignisanzeige (apps/event-viewer). Machine-translated.

event-viewer-title = Ereignisanzeige

everything = Alles
crashes = Abstürze und Fehler
newest-first = Neueste zuerst
up-to-date = Nichts Neues
show-new = { $n } neue zeigen

from-all = Alle ({ $n })
from-services = Systemdienste ({ $n })
from-programs = Programme ({ $n })
from-kernel = Kernel ({ $n })
from-hardware = Hardware ({ $n })

entries = Ereignisse
time = Zeit
source = Quelle
what = Was geschah
kernel = Kernel
started-program = Programm { $n }
gone = { $n ->
    [one] { $n } ältere Zeile fehlt hier: Das Protokoll war voll.
   *[other] { $n } ältere Zeilen fehlen hier: Das Protokoll war voll.
}

nothing = Hier ist nichts.
no-crashes = Seit dem Start des Computers ist hier nichts schiefgegangen.
no-hardware-crashes = Zeilen der Hardware haben keine Stufe. Wählen Sie Alles, um sie zu lesen.
no-programs = Seit dem Start des Computers ist kein Programm abgestürzt. Was Programme schreiben, wird nie protokolliert.

hint = Wählen Sie eine Zeile, um sie ganz zu lesen.
process = Prozess { $n }
since-start = Die Protokolle beginnen mit dem Start des Computers. Speichern Sie sie in den Einstellungen auf der Seite Protokolle.
hardware-off = Das Hardwareprotokoll ist aus. Es wird in den Einstellungen auf der Seite Protokolle eingeschaltet.
lost = { $n ->
    [one] { $n } Zeile konnte nicht geschrieben werden, weil das Protokoll belegt war.
   *[other] { $n } Zeilen konnten nicht geschrieben werden, weil das Protokoll belegt war.
}

fault-memory = Abgestürzt: Es benutzte Speicher, den es nicht hat.
fault-stack = Abgestürzt: Sein Stapel war voll.
fault-write = Abgestürzt: Es schrieb in Speicher, den es nur lesen darf.
fault-code = Abgestürzt: Es wollte etwas ausführen, das kein Code ist.
fault-other = Abgestürzt: Der Prozessor hat es angehalten.
panicked = Abgestürzt: Es fand einen Fehler in sich selbst und beendete sich.
panicked-at = Abgestürzt: Es fand einen Fehler in sich selbst und beendete sich, bei { $file } Zeile { $line }.

event-boot = Toren { $version } ist gestartet.
event-cpu-exception = Der Prozessor hat den Kernel angehalten.
event-kernel-panic = Der Kernel fand einen Fehler in sich selbst und hielt an.
event-no-memory = Der Speicher reichte nicht aus.
event-selftest = Der Selbsttest ist fertig: { $passed } von { $total } bestanden.
event-wx = Speicher ist zugleich beschreibbar und ausführbar. Das darf nie so sein.
event-setting = Die Einstellung { $setting } wurde geändert.
event-reclaimed = { $n } MB, die der Start des Computers brauchte, sind wieder frei.
event-cores = { $n } von { $total } Prozessorkernen sind gestartet.
event-revoked = Gemeinsamer Speicher wurde einem Programm entzogen.
event-wallpaper = Das Hintergrundbild konnte nicht gezeigt werden.
event-unknown = Ein Ereignis, das diese Version nicht kennt.

no-access = Die Protokolle können nicht gelesen werden
no-access-help = Öffnen Sie die Ereignisanzeige aus dem Apps-Menü.

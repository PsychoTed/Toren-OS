# Filer, filhanteraren (apps/files, ADR-0045).

files-title = Filer

back = Bakåt
forward = Framåt
up = Upp
refresh = Uppdatera
menu = Meny

new-folder = Ny mapp
new-document = Nytt textdokument
new-shortcut = Ny genväg
open = Öppna
show-in-files = Visa i Filer
open-with = Öppna med…
start-file = Starta inlåst…
start-windows = Starta…
rename = Byt namn
cut = Klipp ut
copy = Kopiera
paste = Klistra in
remove = Ta bort
create = Skapa
cancel = Avbryt
stop = Stoppa

keys-rename = F2
keys-refresh = F5
keys-cut = Ctrl+X
keys-copy = Ctrl+C
keys-paste = Ctrl+V
keys-remove = Delete
keys-new-folder = Ctrl+Skift+N

places = Platser
place-home = Hem
place-desktop = Skrivbord
place-documents = Dokument
place-pictures = Bilder
place-downloads = Hämtat
place-music = Musik
place-videos = Videor
place-system = System
place-network = Nätverk
network-later = Toren har inget nätverk än
network-later-help = Delade mappar kommer att visas här.

contents = Mappens innehåll
name = Namn
modified = Ändrad
kind = Typ
size = Storlek
ascending = Lägst först
descending = Högst först

kind-folder = Mapp
kind-file = Fil
kind-typed = { $type }-fil
kind-link = Länk
kind-shortcut = Genväg
size-bytes = { $n } B
size-kb = { $n } kB
size-mb = { $n } MB
size-gb = { $n } GB

items = { $n } objekt
empty = Mappen är tom.
new-folder-name = Den nya mappens namn: { $name }|
new-document-name = Det nya textdokumentets namn: { $name }|
rename-to = Nytt namn: { $name }|
remove-file = Ta bort ”{ $name }” för gott?
remove-folder = Ta bort ”{ $name }” och allt i den för gott?
copying = Kopierar… { $n } klara
removing = Tar bort… { $n } klara
stopped = Stoppat. Det som hann bli klart finns kvar.
cut-done = ”{ $name }” flyttas när du klistrar in.
copy-done = ”{ $name }” kopieras när du klistrar in.
links-skipped = Kopierat, men utan { $n ->
    [one] en länk
   *[other] { $n } länkar
}.
no-app = Ingen app kan öppna ”{ $name }” än.
not-opened = ”{ $name }” kunde inte öppnas.
no-choice = Valet av program kan inte öppnas nu.
link-closed = Det här är en länk från ett Linuxprogram. Filer följer inte länkar.

error-not-found = Den finns inte längre.
error-denied = Det är inte tillåtet här.
error-no-space = Disken är full.
error-exists = Namnet är redan upptaget här.
error-name = Ett namn får inte innehålla / eller vara längre än 255 byte.
error-into-itself = En mapp kan inte läggas i sig själv.
error-busy = Disken är upptagen. Försök igen.
error-failed = Det gick inte.

opening = Öppnar dina filer…
access-off = Filer får inte se dina filer
access-off-help = Slå på det i Appmenyn, under Appbehörigheter.
access-none = Dina filer går inte att nå just nu
try-again = Försök igen

place-trash = Papperskorg
restore = Återställ
remove-for-good = Ta bort för gott
empty-trash = Töm papperskorgen
trash-contents = Papperskorgens innehåll
removed = Borttagen
was-in = Låg i
trashed = ”{ $name }” ligger i papperskorgen.
trash-no-space = Disken är full. Skift+Delete tar bort utan papperskorgen.
restored = ”{ $name }” är tillbaka i { $folder }.
restored-home = ”{ $name }” är tillbaka i Hem.
restore-first = Återställ den först, öppna den sedan.
trash-is-empty = Papperskorgen är tom.
empty-question = Ta bort { $n ->
    [one] det enda
   *[other] alla { $n } objekt
} i papperskorgen för gott?

system-items = { $n } objekt. Här kan du titta, men inte ändra något.
system-empty = Inget att visa. Inställningar och sparade lösenord listas aldrig här.
system-only-look = Här kan du titta på systemet, men inte ändra det.
system-closed = Systemet går inte att visa just nu.

# Changing files of the system, after an unlock (ADR-0064).
system-unlock = Ändra systemfiler…
system-waits = Tryck Ctrl+Alt+Del och svara där. Inget program kan lyssna på det du skriver i den vyn.
system-open = Upplåst i { $n } min till. Kopiera en egen fil och ersätt sedan en i system/assets med den.
system-locked-again = Systemet är låst igen.
system-only-replace = Filer i system/assets kan ersättas. Inget annat i systemet kan ändras.
replace = Ersätt
restore-original = Återställ originalet
lock-now = Lås nu
replaced = ”{ $name }” är nu din egen fil. Originalet är kvar.
replaced-logo = ”{ $name }” är nu din egen fil. Den ritas på en egen bakgrundsbild.
original-back = ”{ $name }” är originalet igen.
kind-own = Din egen
kind-own-aside = Din egen, används ej
error-too-large = Filen är för stor för det här.
undo-changes = Ångra ändringar…
go-back = Gå tillbaka
states = Gå tillbaka i ändringarna av systemfiler till:
state-at = Som det var { $time }
state-original = Systemet som det kom med Toren
states-help = Dina egna filer i hemmet rörs inte.
undo-all-question = Använda originalet av alla systemfiler igen?
undo-question = Gå tillbaka till hur det var { $time }?
undo-later-question = Gå tillbaka till hur det var { $time }? Senare lägen försvinner.
undone = Dina systemfiler är som de var { $time }.
undone-all = Alla systemfiler är originalen igen.
use-again = Använd dem igen
used-again = Dina egna systemfiler används igen från nästa start.
system-skipped = Dina egna systemfiler används inte: skrivbordet slutade tidigt två gånger med dem.

# The apps' private data, after the same unlock (ADR-0045 section 10).
place-apps = Appdata
apps-closed = Här ligger det som dina appar har sparat
apps-closed-help = Där kan finnas lösenord och kakor, så det öppnas först efter Ctrl+Alt+Del.
apps-unlock = Öppna appdata…
apps-open = Upplåst i { $n } min till. Ändringar här kan få en app att sluta fungera.
apps-copy-first = Kopiera ”{ $name }” till en egen mapp först, och öppna den där.
apps-empty = Ingen app har sparat något än.

# The desktop itself, which Files draws (ADR-0081).
desktop-contents = Skrivbordet
more-entries = { $n } till…

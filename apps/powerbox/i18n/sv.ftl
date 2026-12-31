# Den betrodda fildialogen (apps/powerbox, ADR-0037).

open-title = Öppna fil: { $app }
save-title = Spara fil: { $app }
folder-title = Välj mapp: { $app }
open-hint = Välj en fil att öppna.
open-write-hint = Välj en fil att öppna. Appen kommer att kunna ändra den.
save-hint = Välj en mapp och skriv ett namn att spara som.
folder-hint = Välj en mapp åt appen.
folder-write-warning = Appen kommer att kunna se och ändra allt i { $folder }.
folder-read-warning = Appen kommer att kunna se allt i { $folder }.
up = Upp
cancel = Avbryt
open = Öppna
save = Spara
choose-folder = Välj den här mappen
entry-folder = { $name }/
file-name = Filnamn: { $name }
filter = Visar: { $label } ({ $extensions })
empty-folder = Mappen är tom.
error-list = Mappen kan inte öppnas.
error-name = Skriv ett giltigt filnamn.
more-above = { $count } till ovanför
more-below = { $count } till nedanför

keep-file = Låt { $app } öppna filen igen senare
keep-folder = Tillåt alltid { $app } i { $folder }
read-only = Skrivskyddad: appen kan inte ändra den

start-title = Starta ett okänt program?
start-question = Starta ”{ $name }”?
start-from = Det kommer inte från appbiblioteket.
start-locked = Det körs inlåst: utan nät och utan dina filer.
start-folder = Det som programmet sparar tas bort innan nästa startas.
start-windows = Det körs i Wine: det når internet, men inte dina filer.
start-windows-folder = Det får en egen C:-disk, som andra program inte ser.
start = Starta

# The question when an installed app tries to reach the home network.
home-title = Nå ditt hemnätverk?
home-app = ”{ $name }”
home-question = vill nå en apparat i ditt hemnätverk.
home-what = Där finns din router, skrivare och andras apparater.
home-later = Du kan ändra dig med hänglåset högst upp på skärmen.
home-allow = Tillåt
home-deny = Tillåt inte

page-title = Behörigheter: { $app }
page-intro = Det här får { $app } göra. Ändringar gäller direkt.
page-internet = Får använda internet
page-network = Får nå andra apparater i ditt hemnätverk
page-sound = Får spela ljud
page-all-files = Får använda alla dina filer: se, ändra och ta bort dem
page-not-all = Aldrig inställningar, sparade lösenord eller det andra program sparar.
page-graphics = Ritar med:
page-graphics-automatic = Automatiskt
page-graphics-always = Grafikkortet
page-graphics-never = Processorn
page-graphics-card = Från nästa start ritar det med grafikkortet.
page-graphics-fetch = Det ritar med grafikkortet när appbiblioteket har uppdaterat det.
page-graphics-processor = Från nästa start ritar det med processorn.
page-no-camera = Kamera och mikrofon: Toren kan inte använda dem ännu.
page-files = Får be om att öppna och spara filer
page-write = Får ändra filer den öppnar, och mappar
page-home = Får se allt i din hemmapp och titta på systemets filer, utom inställningar och det andra appar sparar åt sig själva
page-home-write = Får ändra, flytta och ta bort det
page-nothing-declared = Appen kan inte be om filer.
page-granted = Filer och mappar den får använda:
page-none = Inget ännu.
page-row = { $name } ({ $kind ->
    [folder-write] mapp, kan ändra
    [folder-read] mapp, bara läsa
    [file-write] fil, kan ändra
   *[file-read] fil, bara läsa
}, { $lifetime ->
    [kept] alltid
   *[session] tills appen stängs
})
page-remove = Ta bort
page-add-folder = Lägg till mapp...
page-remove-all = Ta bort alla
page-close = Stäng
page-error-add = Mappen kunde inte läggas till.
page-error-rights = Det gick inte att ändra.
page-back = Tillbaka

# The list of all apps and what each may do.
list-title = Appbehörigheter
list-intro = Vad varje program får göra. Ändringar gäller direkt.
list-all = Alla program
list-internet = Internet
list-home = Hemnätet
list-sound = Ljud
list-files = Filer
list-all-files = Alla mina filer
list-off = Av
list-fixed = Får alltid
list-allowed = Får
list-denied = Får inte
list-toren = { $app } är en del av Toren.
list-linux = { $app } är ett Linuxprogram.
list-windows = { $app } är ett Windowsprogram.
list-none = Inget program ber om det här.
list-choose = Välj ett program för att ändra vad det får göra.
list-allow = Tillåt
list-deny = Tillåt inte
list-open = Ändra...

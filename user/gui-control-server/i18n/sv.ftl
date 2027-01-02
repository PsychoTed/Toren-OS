# Skrivbordet (gui-control-server): startmenyns träd, ADR-0031 avsnitt 2.

menu-group-programs = Program
menu-group-games = Spel
menu-group-tools = Verktyg
menu-group-setup = Installera Toren
menu-group-places = Platser
menu-group-settings = Inställningar
menu-group-power = Ström

menu-app-terminal = Terminal

menu-place-home = Hem
menu-place-documents = Dokument
menu-place-pictures = Bilder
menu-place-downloads = Hämtade filer
menu-place-music = Musik
menu-place-videos = Videor

menu-settings-localisation = Språk och region
menu-settings-localisation-hint = Språk och tangentbordslayout
menu-settings-appearance = Utseende
menu-settings-appearance-hint = Tema och färger
menu-settings-autohide-off = Dölj paneler: av
menu-settings-autohide-on = Dölj paneler: på
menu-settings-autohide-hint = Dölj panelerna när ett fönster är maximerat
menu-settings-permissions = Appbehörigheter
menu-settings-permissions-hint = Vad varje program får göra

menu-power-off = Stäng av (P)
menu-power-restart = Starta om (R)
menu-power-off-question = Stänga av?
menu-power-restart-question = Starta om?
menu-power-cancel = Avbryt
menu-power-confirm = Bekräfta
menu-remove-question = Ta bort programmet?
menu-remove-files = Allt på dess C: försvinner
menu-remove-confirm = Ta bort
menu-start-wine = Starta med Wine
menu-start-proton = Starta med Proton
menu-move-to = Flytta till
menu-not-moved = { $app } kunde inte flyttas
dock-pin = Fäst i panelen
dock-unpin = Lossa från panelen
dock-not-pinned = { $app } kunde inte fästas i panelen
dock-full = Panelen har inte plats för { $app }
dock-close = Stäng fönstret
dock-close-all = Stäng alla dess fönster
menu-remove-ask = Ta bort programmet
menu-proton-question = Hämta Proton?
menu-proton-why = Det ritar med Direct3D
menu-proton-get = Hämta Proton
menu-open-question = Öppna filtypen med
menu-shortcut = Lägg på skrivbordet
menu-shortcut-question = Genväg till
shortcut-no-program = Genvägens program är inte installerat
shortcut-not-made = Det gick inte att göra en genväg till { $app }

# Secure attention view (Ctrl+Alt+Del): the letter in brackets is the key.
trusted-reset-appearance = Återställ utseende (T)
trusted-back = Till skrivbordet (Esc)
# Files asks for an unlock (ADR-0064): two lines, the button, and what may go wrong.
trusted-unlock-ask = Filer vill öppna systemet och appdata
trusted-unlock-password = Lösenordet tillåter det i 10 minuter.
trusted-unlock-words = Dina 24 återställningsord tillåter det i 10 minuter.
trusted-unlock-confirm = Det tillåts i 10 minuter.
trusted-unlock-yes = Tillåt (Enter)
trusted-unlock-checking = Kontrollerar...
trusted-unlock-caps = Caps Lock är på
trusted-unlock-wrong = Fel lösenord
trusted-unlock-wrong-words = Det är inte de 24 orden. Kontrollera stavningen.
trusted-unlock-wait = För många fel lösenord. Vänta innan du försöker igen.
trusted-unlock-gone = Filer frågar inte längre. Börja om från Filer.
trusted-unlock-failed = Det gick inte. Inget är upplåst.
trusted-protect-ask = Tillåta svagare skydd?
trusted-protect-threads-guard = Virtuella maskiner isär, webbsidor om det går
trusted-protect-threads-one = Bara en tråd i varje kärna används
trusted-protect-threads-apart = Två program delar aldrig en kärna samtidigt
trusted-protect-threads-shared = Program får dela en kärna samtidigt
trusted-protect-barrier-on = Spärren mellan program är på
trusted-protect-barrier-off = Spärren mellan program stängs av
trusted-protect-branches-all = Systemet skyddas mot alla program (Spectre)
trusted-protect-branches-guard = Systemet skyddas bara mot främmande program
trusted-protect-branches-off = Systemet skyddas inte mot program (Spectre)
trusted-protect-cards-all = Nätverkskort som når hela minnet används
trusted-protect-cards-shielded = Nätverkskort som når hela minnet används inte
trusted-protect-confirm = Tillåt det bara om du själv har valt det.
trusted-protect-password = Ditt lösenord tillåter det.
trusted-protect-words = Dina 24 återställningsord tillåter det.
trusted-protect-gone = Ingen frågar längre. Börja om i Inställningar.
trusted-protect-failed = Det gick inte. Inget är ändrat.
# The disk manager has a plan (ADR-0078): the title, which the code follows, and how each line begins.
trusted-plan-disk = Ändra disken? Skriv
trusted-plan-which = Disk
trusted-plan-empty = Allt försvinner. Partitioner:
trusted-plan-delete = Ta bort
trusted-plan-format = Radera och formatera
trusted-plan-new = Ny partition
trusted-plan-repair = Reparera partitionstabellen
trusted-plan-hint = Det går inte att ångra. Skriv koden ovan.
trusted-plan-wrong = Det är inte koden ovan.
trusted-plan-gone = Ingen frågar längre. Börja om från Diskar.
trusted-plan-failed = Det gick inte. Inget är ändrat.
trusted-plan-long = För många ändringar för skärmen. Ta färre åt gången.

# Theme preview (ADR-0043): the question, with the seconds left after it.
trusted-trial-question = Behålla utseendet?
trusted-trial-scale = Behålla storleken?
trusted-trial-resolution = Behålla upplösningen?
trusted-trial-keep = Behåll (Super+K)
trusted-trial-back = Gå tillbaka

menu-not-installed = Inte installerad än

# Full-screen indicator (ADR-0024, ADR-0033 section 8).
window-fullscreen-leave = { $app } fyller skärmen: tryck F11 eller Esc för att lämna
window-fullscreen-leave-f11 = { $app } fyller skärmen: tryck F11 för att lämna
# Marker in the title bar of a trusted system dialog (ADR-0024 section 4, ADR-0037).
window-trusted-mark = System

# En app kraschade (DOS-202): ett fel i programmet eller en panik. { $app } är dess namn i menyn.
app-stopped-unexpectedly = { $app } avslutades oväntat
window-no-memory = Det finns inte tillräckligt med minne för ett fönster till

linux-app-starting = { $app } startar
linux-app-slow = { $app } startar fortfarande. Från en långsam disk kan det ta flera minuter
linux-app-no-window = { $app } avslutades utan att visa något fönster
linux-app-running = { $app } är redan igång
linux-app-one-file = { $app } är öppet och tar inte emot fler filer. Stäng det först och öppna sedan filen
linux-app-full = { $app } kan inte starta: det finns för lite ledigt minne. Stäng en annan app först
linux-app-gone = { $app } är inte installerad längre
linux-app-failed = { $app } gick inte att starta
linux-file-not-opened = { $app } kunde inte öppnas
linux-file-no-app = Ingen app här öppnar { $app }
linux-app-removed = { $app } är borttaget
linux-app-open = { $app } är öppet. Stäng det innan du tar bort det
linux-app-not-removed = { $app } gick inte att ta bort
app-rights-not-changed = Det gick inte att ändra vad { $app } får göra
linux-file-title = Okänt Linux-program
linux-file-no-program = { $app } är inget program som den här sortens dator kan köra
linux-file-no-wine = { $app } är ett Windows-program. De behöver Wine, som finns i appbiblioteket
linux-app-no-proton = { $app } ritar med Direct3D. Det behöver Proton, som finns i appbiblioteket
app-waits = (hämtas)
linux-app-other-engine = { $app } är öppet. Stäng det först och välj sedan vad det ska startas med
linux-file-first = { $app } startar strax. Först görs dess C:-disk, vilket tar en minut eller mer
linux-file-no-libraries = { $app } behöver bibliotek som inte finns här. De följer med en app från appbiblioteket

# Användarens egna systemfiler används inte: skrivbordet varade två gånger inte en minut med dem (ADR-0064).
system-files-skipped = Dina egna systemfiler används inte: skrivbordet stannade två gånger. Se System i Filer.
driver-fetched = Toren hämtar en drivrutin från GitHub. Stäng av det i Inställningar, Drivrutiner.
programs-coming = Toren hämtar programmen du valde så snart det finns nätverk. Följ dem i Appbiblioteket.

# Toren looks for updates by itself (ADR-0058). { $app } is the version, and then a number of days over 30.
update-found = Toren OS { $app } finns att hämta. Se Uppdateringar i Inställningar.
update-blind = Toren har inte kunnat leta efter uppdateringar på { $app } dagar. Se Uppdateringar i Inställningar.

# The Wi-Fi panel under the tray's network icon. The name of the network comes after wifi-joined and wifi-joining, and under wifi-password.
wifi-no-service = Wi-Fi finns inte på den här datorn
wifi-broken = Wi-Fi-tjänsten svarar inte
wifi-joined = Ansluten till
wifi-joining = Ansluter till
wifi-starting = Startar Wi-Fi...
wifi-no-card = Inget Wi-Fi-kort som Toren kan använda
wifi-lost = Anslutningen bröts
wifi-idle = Inte ansluten
wifi-cable = Nätverkskabeln används.
wifi-less-protected = Nätverkskortet är mindre skyddat här.
wifi-searching = Söker efter nätverk...
wifi-none = Inga nätverk hittas här
wifi-search = Sök igen
wifi-leave = Koppla från
wifi-connect = Anslut (Enter)
wifi-back = Tillbaka (Esc)
wifi-password = Lösenord för
wifi-short = 8 till 63 tecken, utan å, ä och ö
wifi-wrong = Fel lösenord
wifi-not-found = Nätverket är utom räckhåll
wifi-slow = Inget svar än. Försök igen, eller vänta.
wifi-other = Toren kan inte logga in på den sortens nätverk
wifi-keep = Kom ihåg nätverket (Tabb)
wifi-remembered = Toren ansluter själv efter en start
wifi-readable = Den som tar disken kan läsa lösenordet
wifi-no-disk = Inte sparat: Toren körs utan disk
wifi-full = Inte sparat: Toren minns redan 16
wifi-not-saved = Inte sparat: disken svarar inte
wifi-row-joined = Ansluten
wifi-row-known = Sparat
wifi-row-open = Öppet
wifi-row-other = Stöds inte

# The panel under the loudspeaker.
volume-title = Ljud
volume-now = Volym
volume-off = Ljudet är avstängt
volume-none = Ingen ljudkrets att använda
volume-outputs = Inget ljud över HDMI än
volume-turn-off = Stäng av ljudet (Enter)
volume-turn-on = Slå på ljudet (Enter)

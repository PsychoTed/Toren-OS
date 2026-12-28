# Inställningar (apps/settings).

settings-title = Inställningar
pages = Sidor
appearance = Utseende
theme = Tema
export-hint = Spara färger, hörn och glas som en temafil.
export = Exportera till en fil...
theme-files = Temafiler
exported = Sparat som { $name }
error-settings = Inställningstjänsten svarar inte. Försök igen.
error-dialog = Fildialogen kunde inte öppnas. Försök igen.
error-not-allowed = Appen får inte be om filer. Du kan tillåta det under Appbehörigheter.
error-disk-full = Disken är full. Filen sparades inte.
error-disk-locked = Disken är låst. Filen sparades inte.
error-save = Filen kunde inte sparas.

try-hint = Tryck på ett tema för att prova det i 15 sekunder.
theme-night = Natt
theme-day = Dag
theme-high-contrast = Hög kontrast
import = Importera ett tema...
import-hint = Lägg till ett tema från en fil.
importing = Kontrollerar temafilen...
imported = { $name } är tillagt. Tryck på det för att prova.
import-exists = { $name } finns redan. Inget ändrades.
import-full = Du har 8 sparade teman och fler får inte plats. Inget lades till.
import-invalid = Filen är inget giltigt tema. Inget lades till.
import-contrast = Temats texter skulle bli för svåra att läsa. Inget lades till.
import-reserved = Temat använder en färg som är reserverad för systemdialoger. Inget lades till.
import-too-large = Filen är för stor för att vara ett tema. Inget lades till.
import-unreadable = Filen kunde inte läsas. Inget lades till.
import-failed = Temat kunde inte läggas till. Försök igen.
try-shown = Provar { $name }. Svara högst upp på skärmen för att behålla det.
try-missing = { $name } finns inte kvar.
try-unusable = { $name } är skadat och kan inte användas.
try-failed = { $name } kunde inte visas. Försök igen.

display = Skärm
scale-hint = Storleken på texter, knappar och fönster:
scale-automatic = Automatisk
scale-automatic-hint = Automatisk väljer storlek efter hur många pixlar skärmen har och hur stor den är.
resolution = Bildpunkter att rita:
resolution-hint = Toren förstorar bilden till hela skärmen. Skärmens eget läge ändras inte. Hälften är snabbast.
display-trial = Ditt val syns direkt. Svara högst upp på skärmen för att behålla det, annars är det gamla tillbaka efter 15 sekunder.
display-failed = Det gick inte att ändra. Försök igen.

logs = Loggar
logs-hint = Loggarna berättar vad systemet och programmen har gjort. De hjälper till att hitta varför något gick fel.
hardware-log = Logga vad hårdvaran gör
hardware-log-hint = Valet finns kvar efter en omstart när Toren är installerat på en disk.
hardware-log-failed = Hårdvaruloggen kunde inte slås på eller av. Försök igen.
hardware-log-not-kept = Det gäller nu, men valet kunde inte sparas till nästa start.
logs-save-hint = Spara alla loggar som en fil på ett USB-minne med en partition som heter TOREN-LOGS. Filen är inte krypterad.
logs-save-warning = En USB-mus eller ett USB-tangentbord stannar medan loggarna sparas, oftast i några sekunder.
logs-save = Spara loggarna
logs-saving = Sparar loggarna. Låt USB-minnet sitta i...
logs-saved = Sparat på USB-minnet som { $name }
logs-no-stick = Inget USB-minne har en partition med namnet TOREN-LOGS. Inget sparades.
logs-two-sticks = Mer än en partition heter TOREN-LOGS. Låt en sitta i och försök igen.
logs-stick-unusable = USB-minnet gick inte att använda. Försök igen eller prova ett annat.
logs-stick-silent = USB-minnet svarade inte i tid. Försök igen eller prova ett annat.
logs-busy = Loggarna håller redan på att sparas.
logs-usb-off = USB är avstängt i den här starten av Toren. Inget sparades.
logs-not-saved = Loggarna kunde inte sparas. Försök igen.
logs-no-answer = Loggtjänsten svarar inte. Försök igen.

time = Datum och tid
city-search = Skriv för att söka stad eller land: { $text }|
cities = Städer
no-city = Ingen stad passar. Pröva en annan stad i samma tidszon.
use-city = Använd staden
time-zone-saved = Toren visar nu tiden i { $name }.
time-not-saved = Valet kunde inte sparas. Försök igen.
more-options = Fler alternativ
hardware-clock = Datorns egen klocka visar lokal tid
hardware-clock-hint = Välj detta om du även kör Windows på datorn. Det spelar bara roll tills Toren har hämtat tiden från nätet.

language-and-keyboard = Språk och tangentbord
language-hint = Språket i Torens texter:
keyboard-hint = Tangentbordets layout:
keyboard-us = Amerikansk
keyboard-swedish = Svensk
keyboard-try = Skriv här för att pröva tangentbordet: { $text }|
language-kept = Dina val finns kvar efter en omstart när Toren är installerat på en disk.
keyboard-password = På en installerad disk gäller valen även där du skriver dess lösenord vid start.
language-not-saved = Valet kunde inte sparas. Försök igen.

network = Nätverk
network-hint = Toren håller nätverkskortets drivrutin skild från allt annat. För att även hålla själva kortet borta från Torens minne behöver datorn en IOMMU.
network-cards = Använd nätverkskort som datorn inte kan skärma av
network-risk = Det ger Wi-Fi och kabel på datorer utan en fungerande IOMMU. Men den som tar över drivrutinen eller kortet, till exempel via Wi-Fi, kan då läsa och ändra allt på datorn.
network-off = Utan det används inte ett sådant kort, men ett nätverkskort på USB fungerar ändå. Ett kort som är helt avskärmat används alltid.
network-not-installed = Toren startades inte från en disk där det är installerat, så valet kan inte sparas här. På startraden gör cards=shielded samma sak.
network-saved = Sparat. Det gäller från nästa start.
network-not-saved = Valet kunde inte sparas. Försök igen.

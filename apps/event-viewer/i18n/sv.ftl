# Händelsevisaren (apps/event-viewer).

event-viewer-title = Händelsevisare

everything = Allt
crashes = Krascher och fel
newest-first = Nyast först
up-to-date = Inget nytt
show-new = { $n ->
    [one] Visa { $n } ny
   *[other] Visa { $n } nya
}

from-all = Alla ({ $n })
from-services = Systemtjänster ({ $n })
from-programs = Program ({ $n })
from-kernel = Kärnan ({ $n })
from-hardware = Hårdvara ({ $n })

entries = Händelser
time = Tid
source = Källa
what = Vad som hände
kernel = Kärnan
started-program = Program { $n }
gone = { $n ->
    [one] { $n } äldre rad är borta här: loggen var full.
   *[other] { $n } äldre rader är borta här: loggen var full.
}

nothing = Här finns ingenting.
no-crashes = Inget har gått fel här sedan datorn startade.
no-hardware-crashes = Rader från hårdvaran har ingen nivå. Välj Allt för att läsa dem.
no-programs = Inget program har kraschat sedan datorn startade. Vad program skriver loggas aldrig.

hint = Välj en rad för att läsa hela.
process = Process { $n }
since-start = Loggarna börjar när datorn startar. Spara dem på sidan Loggar i Inställningar om du vill ha dem kvar.
hardware-off = Hårdvaruloggen är av. Den slås på i Inställningar, på sidan Loggar.
lost = { $n ->
    [one] { $n } rad kunde inte skrivas för att loggen var upptagen.
   *[other] { $n } rader kunde inte skrivas för att loggen var upptagen.
}

fault-memory = Kraschade: det använde minne som det inte har.
fault-stack = Kraschade: dess stack var full.
fault-write = Kraschade: det skrev till minne som det bara får läsa.
fault-code = Kraschade: det försökte köra något som inte är kod.
fault-other = Kraschade: processorn stoppade det.
panicked = Kraschade: det hittade ett fel i sig självt och avslutades.
panicked-at = Kraschade: det hittade ett fel i sig självt och avslutades, vid { $file } rad { $line }.

event-boot = Toren { $version } har startat.
event-cpu-exception = Processorn stoppade kärnan.
event-kernel-panic = Kärnan hittade ett fel i sig själv och stannade.
event-no-memory = Minnet räckte inte.
event-selftest = Självtestet är klart: { $passed } av { $total } godkända.
event-wx = Något minne går både att skriva till och att köra som kod. Så får det aldrig vara.
event-setting = Inställningen { $setting } ändrades.
event-reclaimed = { $n } MB som datorns start använde är lediga igen.
event-cores = { $n } av { $total } processorkärnor har startat.
event-revoked = Delat minne togs tillbaka från ett program.
event-wallpaper = Bakgrundsbilden kunde inte visas.
event-unknown = En händelse som den här versionen inte känner till.

no-access = Loggarna kan inte läsas
no-access-help = Öppna Händelsevisaren från appmenyn.

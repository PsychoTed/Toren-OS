# Leistung (apps/usage). Machine-translated.

usage-title = Leistung

processor = Prozessor
memory = Speicher
programs = Programme
cores = { $n ->
    [one] { $n } Kern
   *[other] { $n } Kerne
}
memory-mb = { $used } von { $total } MB
memory-gb = { $used } von { $total } GB
threads-running = { $n ->
    [one] { $n } Thread
   *[other] { $n } Threads
}
share = Gewähltes Programm: { $n } %
processor-graph = Prozessorauslastung in der letzten Minute, jetzt { $n } %
memory-graph = Speichernutzung in der letzten Minute, jetzt { $n } %
threads-graph = Threads in der letzten Minute, jetzt { $n }
core = Kern { $core }: { $n } %

percent = { $n } %
under-one = unter 1 %
kb = { $n } KB
mb = { $n } MB
gb = { $n } GB

running = Laufende Programme
name = Programm
type = Typ
instances = Anzahl
threads = Threads
kernel = Torens Kernel
started-program = Programm { $n }
linux-program = Linux-Programm { $n }
type-kernel = System
type-toren = Toren
type-other = Programm
type-linux = Linux
ascending = Kleinste zuerst
descending = Größte zuerst
hint = Wählen Sie ein Programm, um seinen Anteil in den Diagrammen zu sehen.
chosen = Das gewählte Programm hat in den Diagrammen eine eigene Linie in dieser Farbe.
not-all = Es gibt mehr Programme, als angezeigt werden können.

no-access = Die Zahlen können nicht gelesen werden
no-access-help = Öffnen Sie Leistung über das Menü Apps.

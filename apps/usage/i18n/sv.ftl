# Prestanda (apps/usage).

usage-title = Prestanda

processor = Processor
memory = Minne
programs = Program
cores = { $n ->
    [one] { $n } kärna
   *[other] { $n } kärnor
}
memory-mb = { $used } av { $total } MB
memory-gb = { $used } av { $total } GB
threads-running = { $n ->
    [one] { $n } tråd
   *[other] { $n } trådar
}
share = Valt program: { $n } %
processor-graph = Processoranvändning den senaste minuten, nu { $n } %
memory-graph = Minnesanvändning den senaste minuten, nu { $n } %
threads-graph = Trådar den senaste minuten, nu { $n }
core = Kärna { $core }: { $n } %

percent = { $n } %
under-one = under 1 %
kb = { $n } kB
mb = { $n } MB
gb = { $n } GB

running = Program som körs
name = Program
type = Typ
instances = Antal
threads = Trådar
kernel = Torens kärna
started-program = Program { $n }
linux-program = Linuxprogram { $n }
type-kernel = System
type-toren = Toren
type-other = Program
type-linux = Linux
ascending = Minst först
descending = Störst först
hint = Välj ett program för att se dess andel i graferna.
chosen = Det valda programmet har en egen linje i graferna, i den här färgen.
not-all = Det finns fler program än vad som kan visas.

no-access = Siffrorna går inte att läsa
no-access-help = Öppna Prestanda från Appar-menyn.

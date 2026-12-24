# Performance (apps/usage). English is the source (ADR-0033 section 6). Program names are data.

usage-title = Performance

# The three graphs, and what is under them.
processor = Processor
memory = Memory
programs = Programs
cores = { $n ->
    [one] { $n } core
   *[other] { $n } cores
}
memory-mb = { $used } of { $total } MB
memory-gb = { $used } of { $total } GB
threads-running = { $n ->
    [one] { $n } thread
   *[other] { $n } threads
}
share = Chosen program: { $n } %
processor-graph = Processor use in the last minute, now { $n } %
memory-graph = Memory use in the last minute, now { $n } %
threads-graph = Threads in the last minute, now { $n }
core = Core { $core }: { $n } %

# Amounts.
percent = { $n } %
under-one = under 1 %
kb = { $n } KB
mb = { $n } MB
gb = { $n } GB

# The table.
running = Running programs
name = Program
type = Type
instances = Copies
threads = Threads
kernel = Toren's kernel
# A program without a name of its own, with its process number.
started-program = Program { $n }
linux-program = Linux program { $n }
type-kernel = System
type-toren = Toren
type-other = Program
type-linux = Linux
ascending = Smallest first
descending = Largest first
hint = Choose a program to see its share in the graphs.
chosen = The chosen program has a line of its own in the graphs, in this colour.
not-all = There are more programs than can be shown.

# Without the right to read the numbers.
no-access = The numbers cannot be read
no-access-help = Open Performance from the Apps menu.

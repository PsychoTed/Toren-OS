# Event Viewer (apps/event-viewer). English is the source (ADR-0033 section 6). The lines of the logs are data.

event-viewer-title = Event Viewer

# What to show.
everything = Everything
crashes = Crashes and errors
newest-first = Newest first
up-to-date = Nothing new
show-new = Show { $n } new

# Where it comes from, and how many there are.
from-all = All ({ $n })
from-services = System services ({ $n })
from-programs = Programs ({ $n })
from-kernel = Kernel ({ $n })
from-hardware = Hardware ({ $n })

# The list.
entries = Events
time = Time
source = Source
what = What happened
kernel = Kernel
# A program without a name of its own, with its process number.
started-program = Program { $n }
gone = { $n ->
    [one] { $n } older line is gone here: the log was full.
   *[other] { $n } older lines are gone here: the log was full.
}

# When the list is empty.
nothing = There is nothing here.
no-crashes = Nothing has gone wrong here since the computer started.
no-hardware-crashes = Lines from hardware have no level. Choose Everything to read them.
no-programs = No program has crashed since the computer started. What programs write is never logged.

# Below the list.
hint = Choose a line to read all of it.
process = Process { $n }
since-start = The logs begin when the computer starts. To keep them, save them in Settings, on the page Logs.
hardware-off = The hardware log is off. It is turned on in Settings, on the page Logs.
lost = { $n ->
    [one] { $n } line could not be written because the log was busy.
   *[other] { $n } lines could not be written because the log was busy.
}

# Programs that crash.
fault-memory = Crashed: it used memory that it does not have.
fault-stack = Crashed: its stack was full.
fault-write = Crashed: it wrote to memory that it may only read.
fault-code = Crashed: it tried to run something that is not code.
fault-other = Crashed: the processor stopped it.
panicked = Crashed: it found an error in itself and stopped.
panicked-at = Crashed: it found an error in itself and stopped, at { $file } line { $line }.

# Other events.
event-boot = Toren { $version } has started.
event-cpu-exception = The processor stopped the kernel.
event-kernel-panic = The kernel found an error in itself and stopped.
event-no-memory = There was not enough memory.
event-selftest = The self-test is done: { $passed } of { $total } passed.
event-wx = Some memory can be both written and run as code. It must never be so.
event-setting = The setting { $setting } was changed.
event-reclaimed = { $n } MB that the start of the computer used are free again.
event-cores = { $n } of { $total } processor cores have started.
event-revoked = Shared memory was taken back from a program.
event-wallpaper = The wallpaper could not be shown.
event-unknown = An event that this version does not know.

# Without the right to read the logs.
no-access = The logs cannot be read
no-access-help = Open Event Viewer from the Apps menu.

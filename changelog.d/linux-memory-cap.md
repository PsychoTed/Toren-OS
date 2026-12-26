### The common memory size is a cap, not one flat value (ADR-0068)

The groundwork for the common memory size now caps the total a program is told rather than replacing it
with one fixed value. `Config::memory_cap` (was `common_memory`) and `layout::seen_memory` report the
**real** total up to the cap and the **cap** above it: a machine at or above the cap looks like every other
such machine, while a smaller machine still sees its true size and is never told it has memory it lacks.
Telling a 2 or 4 GiB machine it had 8 GiB would let a web page over-commit (a large allocation, or many
open tabs) and crash, since free and available memory stay real. The cap value (8 GiB, or 16 GiB if 8 is
measured to hurt a larger machine, with the true size everywhere as the last resort) is still to be chosen
from a hardware measurement, and the setting stays off everywhere until then, so no program sees a changed
value yet.

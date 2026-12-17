//! Language support (i18n).
//!
//! Rules:
//! - No user-visible text may be hard-coded. Use `t(Msg::...)`.
//! - English is the source language, the default and the fallback. Swedish
//!   (`lang=sv`) is an optional locale; other languages are translations.
//! - Command names, flags and file names are NEVER translated (scripts must
//!   work regardless of language). Only messages and help texts are.
//! - The macro below requires a text for every language in every message, so
//!   the build stops if a translation is missing.
//!
//! New language: add a variant to `Lang`, a field to the macro and a text per
//! message. The compiler lists exactly which ones are missing.
//!
//! The table holds the shell's texts and lives in the kernel only while the
//! shell does (ADR-0006); it moves to user mode with the shell, where Fluent
//! can handle plurals. The kernel's own messages (the panic screen, fault
//! causes, fatal boot errors) are not in it: they are English with stable
//! codes (`panic::FaultReason`), so a panic never depends on the table and
//! nothing in the kernel needs it once the shell has left.

use core::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Sv,
}

impl Lang {
    pub const ALL: &[Lang] = &[Lang::En, Lang::Sv];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Sv => "sv",
        }
    }

    /// The language's name in the language itself (so you can find your
    /// language even if the interface is in one you don't understand).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Sv => "svenska",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.iter().copied().find(|l| l.code().eq_ignore_ascii_case(code))
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Sv,
        _ => Lang::En,
    }
}

/// Look up a message in the current language.
pub fn t(msg: Msg) -> &'static str {
    msg.text(lang())
}

macro_rules! messages {
    ($($id:ident { en: $en:expr, sv: $sv:expr $(,)? })*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[allow(dead_code)]
        pub enum Msg { $($id),* }

        impl Msg {
            pub fn text(self, lang: Lang) -> &'static str {
                match self {
                    $(Msg::$id => match lang {
                        Lang::En => $en,
                        Lang::Sv => $sv,
                    }),*
                }
            }
        }
    };
}

messages! {
    // ---- Start ----
    Tagline { en: "Own kernel in Rust", sv: "Egen kärna i Rust" }
    Motd { en: "Impossible is just another problem to be solved.", sv: "Omöjligt är bara ännu ett problem att lösa." }
    TypeHelp { en: "Type 'help' for commands.", sv: "Skriv 'help' för kommandon." }

    // ---- Shell ----
    HelpTitle { en: "Commands", sv: "Kommandon" }
    HelpAliases { en: "(DOS and Linux names both work)", sv: "(DOS- och Linux-namn fungerar båda)" }
    HelpFooter { en: "Tab completes, Up/Down browse history, Ctrl+C cancels the line.\nPgUp/PgDn scroll back through output, Pause or Scroll Lock freezes the screen.", sv: "Tab kompletterar, pil upp/ned bläddrar i historiken, Ctrl+C avbryter raden.\nPgUp/PgDn bläddrar bakåt i utdata, Pause eller Scroll Lock fryser skärmen." }
    UnknownCommand { en: "Unknown command:", sv: "Okänt kommando:" }
    TryHelp { en: "(type 'help')", sv: "(skriv 'help')" }
    Usage { en: "Usage:", sv: "Användning:" }
    ArgPath { en: "<path>", sv: "<sökväg>" }
    ArgPathText { en: "<path> <text>", sv: "<sökväg> <text>" }
    ArgText { en: "<text>", sv: "<text>" }
    ArgModel { en: "[disk model]", sv: "[diskmodell]" }

    // ---- Help texts ----
    HelpHelp { en: "Show this list", sv: "Visar den här listan" }
    HelpClear { en: "Clear the screen (also Ctrl+L)", sv: "Rensar skärmen (även Ctrl+L)" }
    HelpEcho { en: "Print text", sv: "Skriver ut text" }
    HelpLs { en: "List files (TFS volume in RAM)", sv: "Listar filer (TFS-volym i RAM)" }
    HelpCat { en: "Show the contents of a file", sv: "Visar innehållet i en fil" }
    HelpWrite { en: "Write a line of text to a file (replaces it)", sv: "Skriver en textrad till en fil (ersätter den)" }
    HelpMkdir { en: "Create a directory", sv: "Skapar en katalog" }
    HelpRm { en: "Remove a file or an empty directory", sv: "Tar bort en fil eller en tom katalog" }
    HelpLsblk { en: "List the disk and its partitions", sv: "Listar disken och dess partitioner" }
    HelpInstall { en: "Install Toren OS on the disk (lists it first; erasing needs its model typed)", sv: "Installerar Toren OS på disken (listar den först; radering kräver att modellen skrivs)" }
    InstallBoot { en: "Install boot: type 'install' to see the disk and what installing does.", sv: "Installationsstart: skriv 'install' för att se disken och vad installationen gör." }
    HelpVer { en: "Show system version", sv: "Visar systemversion" }
    HelpMem { en: "Show memory (-v: all regions)", sv: "Visar minne (-v: alla regioner)" }
    HelpCpu { en: "Show processor", sv: "Visar processor" }
    HelpDate { en: "Show date and time (RTC, UTC)", sv: "Visar datum och tid (RTC, UTC)" }
    HelpWhoami { en: "Who are you?", sv: "Vem är du?" }
    HelpHistory { en: "Show previous commands (arrow keys browse)", sv: "Visar tidigare kommandon (piltangenter bläddrar)" }
    HelpLang { en: "Change display language", sv: "Byter språk" }
    HelpKeymap { en: "Change keyboard layout", sv: "Byter tangentbordslayout" }
    HelpLocale { en: "Show language, keyboard and time zone", sv: "Visar språk, tangentbord och tidszon" }
    HelpReboot { en: "Restart the computer", sv: "Startar om datorn" }
    HelpShutdown { en: "Turn the computer off", sv: "Stänger av datorn" }
    HelpCrash { en: "Cause a fault on purpose (tests protection)", sv: "Orsakar ett fel med flit (testar skydden)" }

    // ---- Files ----
    FsUnavailable { en: "File service unavailable", sv: "Filtjänsten är inte tillgänglig" }

    // ---- ver ----
    Version { en: "version", sv: "version" }
    UnameNote { en: "(Rust, own kernel)", sv: "(Rust, egen kärna)" }
    Bootloader { en: "Bootloader:", sv: "Bootladdare:" }
    Screen { en: "Screen:", sv: "Skärm:" }
    Pixels { en: "pixels", sv: "pixlar" }
    Characters { en: "characters", sv: "tecken" }
    NoScreen { en: "none (serial console only)", sv: "ingen (endast seriell konsol)" }

    // ---- mem ----
    NoMemmap { en: "No memory map from the bootloader.", sv: "Ingen minneskarta från bootladdaren." }
    MemFree { en: "Free RAM:", sv: "Ledigt RAM:" }
    MemReclaim { en: "Reclaimable:", sv: "Återvinningsbart:" }
    MemReclaimNote { en: "(bootloader's, can be reclaimed later)", sv: "(bootladdarens, kan återtas senare)" }
    MemKernel { en: "Kernel itself:", sv: "Kärnan själv:" }
    MemRegions { en: "regions in the memory map ('mem -v' shows all)", sv: "regioner i minneskartan ('mem -v' visar alla)" }
    MemHhdm { en: "Physical memory is mapped at", sv: "Fysiskt minne är speglat från" }
    MemUsable { en: "free", sv: "ledigt" }
    MemReserved { en: "reserved", sv: "reserverat" }
    MemAcpiReclaim { en: "ACPI (reclaimable)", sv: "ACPI (återvinningsbart)" }
    MemAcpiNvs { en: "ACPI NVS", sv: "ACPI NVS" }
    MemBad { en: "bad", sv: "trasigt" }
    MemBootloader { en: "bootloader (reclaimable)", sv: "bootladdare (återvinningsbart)" }
    MemBootloaderReclaimed { en: "bootloader (reclaimed, now free RAM)", sv: "bootladdare (återtaget, nu ledigt RAM)" }
    MemKernelModules { en: "kernel and modules", sv: "kärna och moduler" }
    MemFramebuffer { en: "framebuffer", sv: "bildbuffert" }
    MemUnknown { en: "unknown", sv: "okänt" }

    // ---- cpu, date, whoami ----
    Architecture { en: "Architecture:", sv: "Arkitektur:" }
    Processor { en: "Processor:", sv: "Processor:" }
    NoRtc { en: "No real-time clock on this platform yet.", sv: "Ingen realtidsklocka på den här plattformen ännu." }
    WhoamiNote { en: "(there are no other users yet. You own everything here, as it should be.)", sv: "(det finns inga andra användare än. Du äger allt här, precis som det ska vara.)" }

    // ---- Language and keyboard ----
    Language { en: "Language:", sv: "Språk:" }
    Keyboard { en: "Keyboard:", sv: "Tangentbord:" }
    TimeZone { en: "Time zone:", sv: "Tidszon:" }
    TimeZoneUtc { en: "UTC (time zones are not supported yet)", sv: "UTC (tidszoner stöds inte än)" }
    Available { en: "Available:", sv: "Tillgängliga:" }
    UnknownLanguage { en: "Unknown language:", sv: "Okänt språk:" }
    UnknownKeymap { en: "Unknown keyboard layout:", sv: "Okänd tangentbordslayout:" }
    KeymapSe { en: "Swedish", sv: "svenskt" }
    KeymapUs { en: "US English", sv: "amerikanskt" }

    // ---- Shutdown etc. ----
    Rebooting { en: "Restarting...", sv: "Startar om..." }
    ShuttingDown { en: "Shutting down. Bye!", sv: "Stänger av. Hej då!" }
    CrashWarn { en: "You asked for it...", sv: "Du bad om det..." }


    // ---- v0.2: memory, interrupts, security ----
    Ok { en: "ok", sv: "ok" }
    Violated { en: "VIOLATED", sv: "BRUTET" }
    HelpUptime { en: "Show time since start", sv: "Visar tid sedan start" }
    HelpSleep { en: "Wait a number of seconds", sv: "Väntar ett antal sekunder" }
    HelpPools { en: "Show memory pools", sv: "Visar minnespooler" }
    HelpSecurity { en: "Show which protections are active", sv: "Visar vilka skydd som är aktiva" }
    HelpAcpi { en: "List ACPI tables (hardware description)", sv: "Listar ACPI-tabeller (maskinens beskrivning)" }
    HelpPs { en: "List processes and threads", sv: "Listar processer och trådar" }
    HelpRun { en: "Start a program in user mode", sv: "Startar ett program i användarläge" }
    ArgProgram { en: "<program> [arguments]", sv: "<program> [argument]" }
    HelpPair { en: "Start two programs sharing a new endpoint", sv: "Startar två program som delar en ny endpoint" }
    HelpHwinfo { en: "Show a one-screen hardware report (docs/HARDWARE.md)", sv: "Visar en hårdvarurapport på en skärm (docs/HARDWARE.md)" }
    HelpDriver { en: "Assign or revoke a PCI device capability", sv: "Tilldela eller återkalla en PCI-enhetsrättighet" }
    HelpDisplay { en: "Start a program that owns the screen until it ends", sv: "Startar ett program som äger skärmen tills det avslutas" }
    HelpSession { en: "Start a compositor with the screen and its clients, one endpoint each", sv: "Startar en compositor med skärmen och dess klienter, en endpoint var" }
    ArgSession { en: "<compositor> <client>...", sv: "<compositor> <klient>..." }
    ArgPair { en: "<service> <server> <client>", sv: "<tjänst> <server> <klient>" }
    HelpCap { en: "Capabilities each process holds now (rights, origin)", sv: "Capabilities som varje process har just nu (rättigheter, ursprung)" }
    CapNoProcess { en: "No such process:", sv: "Ingen sådan process:" }
    CapNone { en: "(no capabilities)", sv: "(inga capabilities)" }
    CapRevoked { en: "revoked", sv: "återkallad" }
    CapBudget { en: "created, of", sv: "skapade, av" }
    CapKind { en: "KIND", sv: "SORT" }
    CapObject { en: "OBJECT", sv: "OBJEKT" }
    CapRights { en: "RIGHTS", sv: "RÄTTIGHETER" }
    CapFlags { en: "FLAGS", sv: "FLAGGOR" }
    CapDepth { en: "DEPTH", sv: "DJUP" }
    CapOrigin { en: "ORIGIN", sv: "URSPRUNG" }
    CapKernel { en: "kernel", sv: "kärnan" }
    CapListNoMemory { en: "Out of memory for the list", sv: "Slut på minne för listan" }
    RunStarted { en: "Started process", sv: "Startade process" }
    RunUnknown { en: "Unknown program", sv: "Okänt program" }
    RunFailed { en: "Could not start the program", sv: "Kunde inte starta programmet" }
    RunPrograms { en: "Programs", sv: "Program" }
    ProgHello { en: "Writes one line and exits", sv: "Skriver en rad och avslutar" }
    ProgTicker { en: "Writes a line once per second for 5 s", sv: "Skriver en rad per sekund i 5 s" }
    ProgModule { en: "Program file (ELF) loaded at boot", sv: "Programfil (ELF) laddad vid start" }
    PsProcesses { en: "processes", sv: "processer" }
    PsThreadCount { en: "THREADS", sv: "TRÅDAR" }
    PsMemory { en: "MEMORY", sv: "MINNE" }
    PsName { en: "NAME", sv: "NAMN" }
    PsState { en: "STATE", sv: "LÄGE" }
    PsCpu { en: "CPU (s)", sv: "CPU (s)" }
    PsStack { en: "STACK", sv: "STACK" }
    PsThreads { en: "threads", sv: "trådar" }
    PsSwitches { en: "thread switches since start", sv: "trådbyten sedan start" }
    TestIrqNesting { en: "Locks: interrupts stay off until the last lock is released", sv: "Lås: avbrott av tills sista låset släpps" }
    TestFrameOwnership { en: "Physical blocks: owned, returned with the right size", sv: "Fysiska block: ägda, tillbaka med rätt storlek" }
    TestSleep { en: "Sleep: at least the requested time", sv: "Sömn: minst den begärda tiden" }
    TestCpuIndex { en: "Per-CPU state: valid index, no wraparound", sv: "Per-CPU-tillstånd: giltigt index, ingen modulo" }
    TestCpuInfo { en: "CPU info: registered once, topology unknown, capacity 1024", sv: "CPU-uppgifter: registrerade en gång, okänd topologi, kapacitet 1024" }
    TestAddressSpace { en: "Address spaces: own user half, locked lookup, everything returned", sv: "Adressrymder: egen användarhalva, uppslag med lås, allt tillbaka" }
    TestAddressSpaceSmp { en: "Address spaces on all cores: loaded, tracked, released", sv: "Adressrymder på alla kärnor: laddas, följs, släpps" }
    TestMapNew { en: "mem_map: ranges, quota, rollback leaves others' pages", sv: "mem_map: intervall, kvot, återställning rör inte andras sidor" }
    TestMapNewSmp { en: "mem_map on all cores at once: quota holds, one winner, safe rollback", sv: "mem_map på alla kärnor samtidigt: kvoten håller, en vinnare, säker återställning" }
    TestHeapGrowFault { en: "Heap grows again after a temporary failure", sv: "Heapen växer igen efter ett tillfälligt fel" }
    TestSpawnOom { en: "Creating a thread without memory gives an error, not a stop", sv: "Att skapa en tråd utan minne ger fel, inte stopp" }
    TestDebugWriteOom { en: "User mode: debug_write without memory gives NO_MEMORY", sv: "Användarläge: debug_write utan minne ger NO_MEMORY" }
    TestMemMapTableOom { en: "User mode: mem_map without memory for page tables gives NO_MEMORY", sv: "Användarläge: mem_map utan minne för sidtabeller ger NO_MEMORY" }
    TestUserTls { en: "User mode: FS/GS base per thread, checked values", sv: "Användarläge: FS/GS-bas per tråd, kontrollerade värden" }
    TestPrograms { en: "Programs: run starts a process, ps lists it, exact output", sv: "Program: run startar en process, ps listar den, exakt utdata" }
    TestElfLoad { en: "ELF loader: boot module runs, damaged files refused, pair over IPC", sv: "ELF-laddare: bootmodul körs, skadade filer avvisas, par över IPC" }
    TestIpcDemo { en: "IPC demo: libtoren server and client run as a pair", sv: "IPC-demo: libtoren-server och -klient körs som par" }
    TestSpawn { en: "Process creation: spawner, grants, kill, budget (ADR-0030)", sv: "Processtart: spawner, rättigheter, kill, budget (ADR-0030)" }
    TestMemObjects { en: "Memory objects: shared between spaces, rights per mapping, quota, freed last", sv: "Minnesobjekt: delas mellan rymder, rättigheter per mappning, kvot, frigörs sist" }
    TestMemRevoke { en: "Memory revocation: readers see zeros, writers lose the pages, notification and event", sv: "Återkallat minne: läsare ser nollor, skrivare förlorar sidorna, notifiering och händelse" }
    TestMemStaleRecord { en: "Mapping records follow partial unmaps: a stale writable record never cuts a later read-only mapping", sv: "Mappningsposter följer delvis avmappning: en inaktuell skrivbar post skär aldrig en senare läsmappning" }
    TestDisplay { en: "Screen capability: write-combining mapping of the real pixels, one owner, console back after", sv: "Skärmkapabilitet: write-combining-mappning av riktiga pixlar, en ägare, konsolen tillbaka efteråt" }
    ConsoleScrollback { en: " History: PgUp/PgDn, any key returns ", sv: " Historik: PgUp/PgDn, valfri tangent går tillbaka " }
    ConsoleFrozen { en: " Paused: Pause/Scroll Lock or any key resumes ", sv: " Pausad: Pause/Scroll Lock eller valfri tangent fortsätter " }
    TestConsoleScrollback { en: "Console scrollback: history bounded, Page Up/Down move the view, output keeps a frozen view, any key returns", sv: "Konsolhistorik: begränsad historik, Page Up/Down flyttar vyn, utdata rubbar inte en fryst vy, valfri tangent går tillbaka" }
    TestInput { en: "Input events: scancodes and mouse packets decoded, overflow reported, notification raised", sv: "Indatahändelser: scancodes och muspaket avkodas, överflöd rapporteras, notifiering höjs" }
    TestEndpointBind { en: "Endpoints bound to one notification: calls and disconnects wake a server with many clients", sv: "Endpoints kopplade till en notifiering: anrop och frånkopplingar väcker en server med många klienter" }
    TestPersonality { en: "User mode: personality per process, unknown calls refused", sv: "Användarläge: personlighet per process, okända anrop vägras" }
    TestMapPhys { en: "map_phys: errors, attribute checks, rollback", sv: "map_phys: fel, kontroll av egenskaper, återställning" }
    TestSpawnSmp { en: "Threads created and ended on all cores at once", sv: "Trådar skapas och avslutas på alla kärnor samtidigt" }
    TestStacks { en: "Stacks: limit, reuse, rollback, guard area", sv: "Stackar: gräns, återanvändning, återställning, skyddsområde" }
    TestThreads { en: "Threads: run, yield, sleep, preempt, exit", sv: "Trådar: kör, lämnar, sover, avbryts, avslutas" }
    HelpIrq { en: "Interrupts per processor core", sv: "Avbrott per processorkärna" }
    HelpStress { en: "Stress test threads on all cores", sv: "Stresstestar trådar på alla kärnor" }
    StressRunning { en: "Stress test running for", sv: "Stresstest pågår i" }
    StressCpusUsed { en: "cores used", sv: "kärnor användes" }
    StressOps { en: "operations", sv: "operationer" }
    CpuCores { en: "Cores:", sv: "Kärnor:" }
    CpuRunning { en: "RUNNING", sv: "KÖR" }
    TestSmp { en: "SMP: threads on several cores, shared lock", sv: "SMP: trådar på flera kärnor, delat lås" }
    TestPagingSmp { en: "Page tables: map, unmap, translate and audit on all cores at once", sv: "Sidtabeller: map, unmap, translate och granskning på alla kärnor samtidigt" }
    TestTlb { en: "TLB shootdown: other core forgets old mapping", sv: "TLB-shootdown: annan kärna glömmer gammal mappning" }
    TestShootdownStall { en: "Shootdown time limit counts standstill, not waiting", sv: "Shootdownens tidsgräns räknar stillastående, inte väntan" }
    TestPinnedFairness { en: "Scheduler: a pinned thread runs soon even when other threads spin", sv: "Schemaläggaren: en bunden tråd får köra snart även när andra trådar snurrar" }
    TestIst { en: "Own stacks for double fault, NMI and machine check on every core", sv: "Egna stackar för dubbelfel, NMI och maskinkontroll på varje kärna" }
    TestUserMode { en: "User mode: program runs, makes system calls and exits", sv: "Användarläge: program kör, gör systemanrop och avslutas" }
    TestUserPreempt { en: "User mode: timer interrupts a program that never yields", sv: "Användarläge: timern avbryter ett program som aldrig lämnar CPU:n" }
    TestUserFaults { en: "User mode: faults stop the program, not the kernel", sv: "Användarläge: fel stoppar programmet, inte kärnan" }
    TestUserIo { en: "User mode: system calls with pointers, bad pointers refused", sv: "Användarläge: systemanrop med pekare, felaktiga pekare vägras" }
    TestUserMem { en: "User mode: memory and threads, exit ends all threads", sv: "Användarläge: minne och trådar, exit avslutar alla trådar" }
    TestUserSmp { en: "User mode: programs on all cores at once", sv: "Användarläge: program på alla kärnor samtidigt" }
    TestUserImage { en: "User mode: program image and entry point checked before allocation", sv: "Användarläge: programavbild och ingångspunkt kontrolleras före allokering" }
    TestFsgsbase { en: "FSGSBASE off on all cores", sv: "FSGSBASE av på alla kärnor" }
    TestCaps { en: "Capabilities: rights only shrink, revocation reaches all descendants, budget, no leaks", sv: "Capabilities: rättigheter krymper bara, återkallning når alla ättlingar, budget, inga läckor" }
    TestCapsSmp { en: "Capabilities: derive and revoke on several cores at once", sv: "Capabilities: härled och återkalla på flera kärnor samtidigt" }
    TestCapList { en: "cap list: kind, rights, flags, depth, origin; transfer, revocation", sv: "cap list: sort, rättigheter, flaggor, djup, ursprung; överföring, återkallelse" }
    TestWakeIpi { en: "A thread woken on an idle core runs at once (reschedule IPI), not at the next tick", sv: "En tråd som väcks på en ledig kärna kör direkt (IPI), inte vid nästa tick" }
    TestUserCaps { en: "User mode: capability syscalls, misuse refused, cleaned up at exit", sv: "Användarläge: capability-anrop, missbruk nekas, städas vid avslut" }
    TestIpc { en: "IPC: call, receive, reply, capability transfer, timeouts, PEER_DEAD", sv: "IPC: anrop, mottagning, svar, överföring av capabilities, tidsgränser, PEER_DEAD" }
    TestUserIpc { en: "User mode: a client and a server talk over an endpoint", sv: "Användarläge: en klient och en server pratar via en endpoint" }
    TestNotify { en: "Notifications: signals merge, are never lost across cores, PEER_DEAD", sv: "Notifieringar: signaler slås ihop, försvinner aldrig mellan kärnor, PEER_DEAD" }
    TestUnmapBatch { en: "mem_unmap: one TLB shootdown per batch, not per page", sv: "mem_unmap: en TLB-shootdown per omgång, inte per sida" }
    TestTableQuota { en: "Page tables count against the process memory quota", sv: "Sidtabeller räknas mot processens minneskvot" }
    TestThreadExitRace { en: "User mode: simultaneous thread exits always give an exit status", sv: "Användarläge: samtidiga trådavslut ger alltid avslutsstatus" }
    HelpLog { en: "Show the event log", sv: "Visar händelseloggen" }
    HelpJson { en: "* also gives JSON for scripts: add --json", sv: "* ger även JSON för skript: lägg till --json" }
    NoJson { en: "No --json for this command:", sv: "Inget --json för det här kommandot:" }
    LogTotal { en: "Events since start:", sv: "Händelser sedan start:" }
    LogDropped { en: "lost (log busy)", sv: "förlorade (loggen upptagen)" }
    EvBootComplete { en: "System started", sv: "Systemet har startat" }
    EvCpuException { en: "CPU exception", sv: "CPU-undantag" }
    EvKernelPanic { en: "Kernel panic", sv: "Kärnpanik" }
    EvMemoryAllocationFailed { en: "Memory allocation failed", sv: "Minnesallokeringen misslyckades" }
    EvSelftestFinished { en: "Self-test finished", sv: "Självtestet är klart" }
    EvWxAuditFailed { en: "W^X audit found violations", sv: "W^X-granskningen hittade överträdelser" }
    EvSmpStarted { en: "Processor cores started", sv: "Processorkärnor startade" }
    EvMemoryRevoked { en: "Shared memory was revoked: a mapping was zeroed or removed", sv: "Delat minne återkallades: en mappning nollades eller togs bort" }
    EvUserFault { en: "A program was stopped after a CPU exception", sv: "Ett program stoppades efter ett processorundantag" }
    EvMemoryReclaimed { en: "Bootloader memory reclaimed", sv: "Bootladdarens minne återtaget" }
    EvSettingChanged { en: "Setting changed", sv: "Inställningen ändrades" }
    HelpSelftest { en: "Test memory, W^X, timer, events and JSON", sv: "Testar minne, W^X, timer, händelser och JSON" }
    ArgSeconds { en: "<seconds>", sv: "<sekunder>" }
    TimerCalibration { en: "Timer calibration", sv: "Timerkalibrering" }
    Uptime { en: "Up:", sv: "Igång:" }

    MemPhysTotal { en: "Physical RAM (managed):", sv: "Fysiskt RAM (hanterat):" }
    MemUsed { en: "Used:", sv: "Använt:" }
    MemHeap { en: "Kernel heap:", sv: "Kärnans heap:" }
    MemOfWhichUsed { en: "used", sv: "använt" }
    MemPageTables { en: "Page tables:", sv: "Sidtabeller:" }
    MemHugePages { en: "large pages (2 MiB)", sv: "stora sidor (2 MiB)" }
    MemSlab { en: "Slab caches:", sv: "Slab-cachar:" }
    MemSlabObjects { en: "objects in use", sv: "objekt används" }
    MemSlabClasses { en: "Slab caches per size (in use / capacity):", sv: "Slab-cachar per storlek (används / kapacitet):" }
    TestSlab { en: "Slab: separate objects, zeroed, empty slabs returned", sv: "Slab: separata objekt, nollställt, tomma slabs tillbaka" }
    MemBuddy { en: "Free blocks per size:", sv: "Lediga block per storlek:" }

    PoolSystem { en: "System RAM", sv: "Systemminne" }
    PoolFramebuffer { en: "Framebuffer", sv: "Bildbuffert" }
    PoolNote { en: "Only the system pool has an allocator so far. Graphics drivers add VRAM pools later.", sv: "Bara systempoolen har en allokator än. Grafikdrivrutiner lägger till VRAM-pooler senare." }

    SecOn { en: "on", sv: "på" }
    SecOff { en: "off", sv: "av" }
    SecUnsupported { en: "not supported by this CPU", sv: "stöds inte av den här processorn" }
    SecWx { en: "Virtual W^X (no mapping both writable and executable)", sv: "Virtuell W^X (ingen mappning skrivbar och körbar)" }
    SecWxPhys { en: "Physical W^X (no code page writable via any alias)", sv: "Fysisk W^X (ingen kodsida skrivbar via alias)" }
    SecExecPages { en: "executable pages", sv: "körbara sidor" }
    SecMappings { en: "mappings checked", sv: "mappningar kontrollerade" }
    SecNx { en: "NX (data cannot be executed)", sv: "NX (data går inte att köra)" }
    SecWp { en: "WP (read-only applies to the kernel too)", sv: "WP (skrivskydd gäller även kärnan)" }
    SecSmep { en: "SMEP (kernel never runs user code)", sv: "SMEP (kärnan kör aldrig användarkod)" }
    SecSmap { en: "SMAP (kernel never reads user memory by accident)", sv: "SMAP (kärnan läser aldrig användarminne av misstag)" }
    SecUmip { en: "UMIP (hides kernel addresses from programs)", sv: "UMIP (döljer kärnadresser för program)" }
    SecKaslr { en: "KASLR (kernel at a random address)", sv: "KASLR (kärnan på slumpad adress)" }
    SecGuard { en: "Guard pages (stacks, heap)", sv: "Skyddssidor (stackar, heap)" }
    SecZero { en: "Zeroing (pages on alloc, heap on free)", sv: "Nollställning (sidor vid allokering, heap vid free)" }
    SecRandom { en: "Hardware random numbers (RDRAND)", sv: "Slumptal från hårdvaran (RDRAND)" }
    SecRandomWeak { en: "missing, using timer (weak)", sv: "saknas, använder timer (svagt)" }
    SecIommu { en: "IOMMU (protection against DMA)", sv: "IOMMU (skydd mot DMA)" }
    SecIommuFound { en: "found, not used yet", sv: "finns, används inte än" }
    DmaOrphan { en: "orphaned DMA", sv: "kvarhållen DMA" }
    DmaOrphanPages { en: "pages", sv: "sidor" }
    DmaOrphanDrain { en: "PCIe transaction drain failed", sv: "PCIe-transaktionerna kunde inte tömmas" }
    DmaOrphanQuiescence { en: "device quiescence not verified", sv: "enhetens stopp kunde inte verifieras" }
    DmaOrphanReset { en: "DMA reset and invalidation not verified", sv: "DMA-återställning och invalidering kunde inte verifieras" }
    SecIommuNone { en: "not found", sv: "saknas" }
    SecTier { en: "Security tier (ADR-0026)", sv: "Säkerhetsnivå (ADR-0026)" }
    SecTierNoIommu { en: "Basic: no IOMMU", sv: "Basic: ingen IOMMU" }
    SecTierNotEnforced { en: "Basic: IOMMU found, not enforced yet", sv: "Basic: IOMMU finns, används inte än" }
    SecMemEnc { en: "Memory encryption", sv: "Minneskryptering" }
    SecMemEncSupported { en: "supported by CPU, not enabled yet", sv: "stöds av CPU:n, inte påslagen än" }
    SecMemEncNone { en: "not supported by this CPU", sv: "stöds inte av den här processorn" }
    SecKernelAt { en: "kernel loaded at", sv: "kärnan laddad på" }
    SecPagesChecked { en: "pages checked", sv: "sidor kontrollerade" }
    SecViolations { en: "violations", sv: "brott" }

    AcpiTables { en: "ACPI tables:", sv: "ACPI-tabeller:" }
    AcpiCpus { en: "Processors:", sv: "Processorer:" }
    AcpiNone { en: "No ACPI found.", sv: "Ingen ACPI hittad." }
    AcpiIoapic { en: "I/O APIC at", sv: "I/O APIC på" }

    TestFrames { en: "Physical pages: allocate, zeroed, free, merge", sv: "Fysiska sidor: allokera, nollställt, frigör, slå ihop" }
    TestHeap { en: "Heap: Vec, String, Box, growth, zeroing", sv: "Heap: Vec, String, Box, tillväxt, nollställning" }
    TestRefuse { en: "W^X: map() refuses writable+executable", sv: "W^X: map() vägrar skrivbar+körbar" }
    TestSections { en: "Kernel sections: code RX, constants R, data RW+NX", sv: "Kärnans sektioner: kod RX, konstanter R, data RW+NX" }
    TestWx { en: "W^X audit, virtual and physical (all aliases)", sv: "W^X-granskning, virtuell och fysisk (alla alias)" }
    TestHhdm { en: "Kernel code is read-only via HHDM too", sv: "Kärnkoden är skrivskyddad även via HHDM" }
    TestAlias { en: "Audit rejects an executable alias of writable memory", sv: "Granskningen underkänner ett körbart alias till skrivbart minne" }
    TestGuard { en: "Guard pages are unmapped", sv: "Skyddssidorna är omappade" }
    TestPciMcfg { en: "PCI MCFG", sv: "PCI MCFG" }
    TestTimer { en: "Timer: interrupts arrive", sv: "Timer: avbrott kommer" }
    TestPowerCap { en: "Power: only the power capability may turn off", sv: "Ström: bara strömrättigheten får stänga av" }
    TestEntropy { en: "Entropy: BLAKE2s and ChaCha20 vectors, fresh output", sv: "Entropi: BLAKE2s- och ChaCha20-vektorer, ny utdata" }
    TestAcpiPower { en: "ACPI: power-off and reset registers", sv: "ACPI: register för avstängning och omstart" }
    TestReclaim { en: "Bootloader memory reclaimed, copies kept", sv: "Bootladdarens minne återtaget, kopior sparade" }
    TestEvents { en: "Events: logged with stable IDs and fields", sv: "Händelser: loggas med stabila ID:n och fält" }
    TestJson { en: "JSON: structure and escaping (RFC 8259)", sv: "JSON: struktur och escaping (RFC 8259)" }
    Pass { en: "OK", sv: "OK" }
    Fail { en: "FAILED", sv: "MISSLYCKADES" }
    TestSummary { en: "tests passed", sv: "tester godkända" }
    SelftestNotBuilt { en: "This kernel has no self-tests built in (a release build). They run in every test build: make test, or build with --features selftest.", sv: "Den här kärnan har inga självtester inbyggda (en release-byggnad). De körs i varje testbygge: make test, eller bygg med --features selftest." }

    FaultAlias { en: "(write through the HHDM alias of kernel code: physical W^X)", sv: "(skrivning via HHDM-aliaset till kärnkoden: fysisk W^X)" }

    // ---- Errors ----
}

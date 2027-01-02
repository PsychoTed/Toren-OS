// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shell's texts in every language it speaks (ADR-0006).
//!
//! English is the source language, the default and the fallback; Swedish is
//! an optional locale. Command names, flags and file names are never
//! translated, only messages and help texts. Every message must have a text
//! for every language: the `match` in [`t`] does not compile otherwise.
//!
//! These texts left the kernel with the shell: the kernel keeps only its own
//! critical messages, in English with stable codes.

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

    /// The language's name in the language itself.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Sv => "svenska",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL
            .iter()
            .copied()
            .find(|l| l.code().eq_ignore_ascii_case(code))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Msg {
    Motd,
    TypeHelp,
    InstallBoot,
    UpdateBoot,
    HelpTitle,
    HelpAliases,
    HelpFooter,
    UnknownCommand,
    TryHelp,
    Usage,
    ArgPath,
    ArgPathText,
    ArgText,
    ArgSeconds,
    HelpHelp,
    HelpClear,
    HelpEcho,
    HelpLs,
    HelpCd,
    HelpPwd,
    PathTooLong,
    PathWithSpace,
    HelpCat,
    HelpWrite,
    HelpMkdir,
    HelpRm,
    HelpLsblk,
    HelpForeign,
    ForeignUnavailable,
    ArgScript,
    HelpRhai,
    RhaiUnavailable,
    HelpVer,
    HelpTime,
    HelpWhoami,
    HelpHistory,
    HelpLang,
    HelpReboot,
    HelpShutdown,
    HelpUptime,
    HelpSleep,
    HelpExit,
    Version,
    UnameNote,
    WhoamiNote,
    NoClock,
    FromNetwork,
    Language,
    UnknownLanguage,
    Available,
    Rebooting,
    ShuttingDown,
    Uptime,
    FsUnavailable,
    BootTestOnly,
    HelpInstall,
    HelpUpdate,
    InstallElsewhere,
    InstallFromStick,
    UpdateElsewhere,
    UpdateLooking,
    UpdateNoFile,
    UpdateFailed,
    ArgUpdate,
    UpdateAsking,
    UpdateLatest,
    UpdateNewer,
    UpdateGetting,
    UpdateStale,
    UpdateUnusable,
    UpdateNoKey,
    ArgCode,
    InstallFailed,
    TimerCalibration,
    ProgramEnded,
    Cancelled,
    NoPower,
    NoSystemInfo,
    HelpNet,
    HelpPing,
    ArgHost,
    NoNet,
    NetNoDevice,
    NetNoCarrier,
    NetConfiguring,
    NetOnline,
    NetCard,
    NetIp,
    NetRouter,
    NetDns,
    NetOffline,
    NetBusy,
    NetTimeout,
    NetNoNameServer,
    NetBadName,
    NetNotFound,
    NetAddress,
    NetRight,
    NetRefused,
    NetReset,
    HelpFetch,
    ArgPage,
    TlsUntrusted,
    TlsOtherName,
    TlsTime,
    TlsCertificate,
    TlsIncompatible,
    TlsBroken,
    TlsCut,
    HelpApps,
    ArgApps,
    AppsMarks,
    AppsNone,
    AppsThere,
    AppsDone,
    AppsRemoved,
    AppsUpdated,
    AppsServer,
    AppsDisk,
    AppsRepository,
    AppsOld,
    AppsUnknown,
    AppsNotInstalled,
    AppsIncomplete,
    AppsNoSpace,
    AppsNoMemory,
    HelpUdp,
    ArgUdp,
    NetTooLong,
    HelpWifi,
    ArgSound,
    HelpSound,
    HelpGraphics,
    NoGraphics,
    GraphicsOff,
    GraphicsBroken,
    GraphicsAnswers,
    GraphicsOpen,
    GraphicsTurn,
    GraphicsMemory,
    NoSound,
    SoundBroken,
    SoundUsage,
    SoundVolume,
    SoundOff,
    SoundTest,
    ArgWifi,
    NoWifi,
    WifiBroken,
    WifiPassword,
    WifiRemember,
    WifiRemembered,
    WifiReadable,
    WifiNoDisk,
    WifiOpen,
    WifiFull,
    WifiUnknown,
    WifiNotSaved,
    WifiNone,
    WifiForgotten,
    WifiMayHide,
    WifiScanning,
    WifiNothing,
    WifiNoPassword,
    WifiOtherLogin,
    WifiJoining,
    WifiStillJoining,
    WifiStarting,
    WifiJoined,
    WifiCable,
    WifiWrongPassword,
    WifiNotFound,
    WifiBadRequest,
    WifiNoCard,
    WifiIdle,
    WifiLost,
    HelpRun,
    ArgProgram,
    HelpLinux,
    ArgLinux,
    LinuxFailed,
    HelpPair,
    ArgPair,
    HelpDriver,
    HelpDisplay,
    HelpSession,
    ArgSession,
    HelpKeymap,
    HelpKeytest,
    KeytestStart,
    KeytestKey,
    KeytestEnd,
    HelpTheme,
    HelpSettings,
    NoSettings,
    SettingsSaved,
    SettingsAsks,
    SettingsReset,
    SettingsFailed,
    ThemeUnused,
    ThemeMalformed,
    ThemeChecked,
    ThemeMissing,
    ThemeDeleted,
    ThemeReplaced,
    ThemeFull,
    ThemeSaved,
    ThemeExists,
    ThemeInvalid,
    ThemeClamped,
    ThemeApplied,
    ThemeTried,
    ThemeExported,
    ThemeContrast,
    ThemeReserved,
    SettingsDesktopOnly,
    SettingsChangedMark,
    UnknownTheme,
    UnknownSetting,
    InvalidValue,
    HelpLocale,
    RunStarted,
    RunUnknown,
    RunFailed,
    RunPrograms,
    Keyboard,
    UnknownKeymap,
    KeymapSe,
    KeymapUs,
    TimeZone,
    TimeZoneUtc,
    NoLauncher,
    ScreenBusy,
    NoScreen,
    PciInvalid,
    PciRevoked,
    PciNoAssignment,
    PciBusy,
    Truncated,
    HelpMem,
    HelpCpu,
    HelpPools,
    HelpSecurity,
    HelpAcpi,
    HelpPs,
    HelpHwinfo,
    HelpCap,
    HelpIrq,
    HelpLog,
    MemPhysTotal,
    MemFree,
    MemUsed,
    MemPromised,
    MemPrograms,
    MemSystem,
    MemOfWhichPrograms,
    MemReserve,
    MemSwap,
    MemSwapUsed,
    MemStowed,
    MemStowedWhere,
    MemHeap,
    MemOfWhichUsed,
    MemPageTables,
    MemHugePages,
    MemSlab,
    MemSlabObjects,
    MemBuddy,
    MemSlabClasses,
    NoMemmap,
    MemRegions,
    MemUsable,
    MemReserved,
    MemAcpiReclaim,
    MemAcpiNvs,
    MemBad,
    MemBootloader,
    MemBootloaderReclaimed,
    MemKernelModules,
    MemFramebuffer,
    MemUnknown,
    Architecture,
    Processor,
    CpuCores,
    CpuRunning,
    CpuAtStart,
    CpuAsked,
    PoolSystem,
    PoolFramebuffer,
    PoolNote,
    SecOn,
    SecOff,
    SecUnsupported,
    SecWx,
    SecWxPhys,
    SecExecPages,
    SecMappings,
    SecNx,
    SecWp,
    SecSmep,
    SecSmap,
    SecUmip,
    SecIsolation,
    SecIsolationNotNeeded,
    SecIsolationMissing,
    SecThreads,
    SecThreadsRest,
    SecThreadsShared,
    SecThreadsApart,
    SecThreadsGuard,
    SecThreadsGuardFew,
    SecThreadsLeak,
    SecThreadsNone,
    SecThreadsUnknown,
    SecBarrier,
    SecBarrierOff,
    SecBarrierNone,
    SecBranches,
    SecBranchesAll,
    SecBranchesGuard,
    SecBranchesAlways,
    SecBranchesOff,
    SecBranchesNone,
    SecBuffers,
    SecBuffersLeft,
    SecDivider,
    SecDividerLeft,
    SecKaslr,
    SecGuard,
    SecZero,
    SecRandom,
    SecRandomWeak,
    SecIommu,
    SecIommuInterrupts,
    SecIommuOff,
    SecIommuPartly,
    SecIommuStopped,
    SecIommuNone,
    SecCard,
    SecCardAll,
    SecCardPart,
    SecTier,
    SecTierNoIommu,
    SecTierIommuOff,
    SecTierIommuPartly,
    SecTierInterrupts,
    SecTierNoTpm,
    SecMemEnc,
    SecMemEncSupported,
    SecMemEncNone,
    SecViolations,
    Violated,
    DmaOrphan,
    DmaOrphanPages,
    DmaOrphanDrain,
    DmaOrphanQuiescence,
    DmaOrphanReset,
    AcpiTables,
    AcpiCpus,
    AcpiNone,
    AcpiIoapic,
    PsName,
    PsThreadCount,
    PsMemory,
    PsState,
    PsCpu,
    PsStack,
    PsProcesses,
    PsThreads,
    PsSwitches,
    CapNoProcess,
    CapNone,
    CapRevoked,
    CapBudget,
    CapKind,
    CapObject,
    CapRights,
    CapFlags,
    CapDepth,
    CapOrigin,
    CapKernel,
    CapListNoMemory,
    LogTotal,
    LogDropped,
    LogLines,
    LogGone,
    ArgLines,
    HwLogOn,
    HwLogOff,
    HwLogEmpty,
    HwLogFailed,
    LogSaveOpen,
    LogStart,
    LogStarted,
    LogSaving,
    LogSaved,
    LogNotSaved,
    EvBootComplete,
    EvCpuException,
    EvKernelPanic,
    EvMemoryAllocationFailed,
    EvSelftestFinished,
    EvWxAuditFailed,
    EvSettingChanged,
    EvMemoryReclaimed,
    EvSmpStarted,
    EvUserFault,
    EvMemoryRevoked,
    EvWallpaperUnavailable,
    EvProgramPanicked,
}

/// The text of `msg` in `lang`.
pub fn t(lang: Lang, msg: Msg) -> &'static str {
    let (en, sv) = match msg {
        Msg::Motd => (
            "Impossible is just another problem to be solved.",
            "Omöjligt är bara ännu ett problem att lösa.",
        ),
        Msg::TypeHelp => ("Type 'help' for commands.", "Skriv 'help' för kommandon."),
        Msg::InstallBoot => (
            "Install boot: type 'install' to see the disk and what installing does.",
            "Installationsstart: skriv 'install' för att se disken och vad installationen gör.",
        ),
        Msg::UpdateBoot => (
            "Update boot: type 'update' to see the disk and what updating does.",
            "Uppdateringsstart: skriv 'update' för att se disken och vad uppdateringen gör.",
        ),
        Msg::HelpTitle => ("Commands", "Kommandon"),
        Msg::HelpAliases => (
            "(DOS and Linux names both work)",
            "(DOS- och Linux-namn fungerar båda)",
        ),
        Msg::HelpFooter => (
            "Tab completes, Up/Down browse history, Ctrl+C cancels the line or the running command.\nPgUp/PgDn scroll back through output, Pause or Scroll Lock freezes the screen.",
            "Tab kompletterar, pil upp/ned bläddrar i historiken, Ctrl+C avbryter raden eller kommandot som körs.\nPgUp/PgDn bläddrar bakåt i utdata, Pause eller Scroll Lock fryser skärmen.",
        ),
        Msg::UnknownCommand => ("Unknown command:", "Okänt kommando:"),
        Msg::TryHelp => ("(type 'help')", "(skriv 'help')"),
        Msg::Usage => ("Usage:", "Användning:"),
        Msg::ArgPath => ("<path>", "<sökväg>"),
        Msg::ArgPathText => ("<path> <text>", "<sökväg> <text>"),
        Msg::ArgText => ("<text>", "<text>"),
        Msg::ArgSeconds => ("<seconds>", "<sekunder>"),
        Msg::HelpHelp => ("Show this list", "Visar den här listan"),
        Msg::HelpClear => (
            "Clear the screen (also Ctrl+L)",
            "Rensar skärmen (även Ctrl+L)",
        ),
        Msg::HelpEcho => ("Print text", "Skriver ut text"),
        Msg::HelpLs => ("List files", "Listar filer"),
        Msg::HelpCd => (
            "Go to a folder ('..' is the one above; alone: home)",
            "Går till en mapp ('..' är den ovanför; ensamt: hem)",
        ),
        Msg::HelpPwd => ("Show which folder you are in", "Visar vilken mapp du är i"),
        Msg::PathTooLong => ("The path is too long", "Sökvägen är för lång"),
        Msg::PathWithSpace => (
            "This command cannot use a path with a space in it",
            "Kommandot kan inte använda en sökväg med mellanslag",
        ),
        Msg::HelpCat => ("Show the contents of a file", "Visar innehållet i en fil"),
        Msg::HelpWrite => (
            "Write a line of text to a file (replaces it)",
            "Skriver en textrad till en fil (ersätter den)",
        ),
        Msg::HelpMkdir => ("Create a directory", "Skapar en katalog"),
        Msg::HelpRm => (
            "Remove a file or an empty directory",
            "Tar bort en fil eller en tom katalog",
        ),
        Msg::HelpLsblk => (
            "List the disk and its partitions",
            "Listar disken och dess partitioner",
        ),
        Msg::HelpForeign => (
            "Read the disk's other partitions (FAT, exFAT, ext4, NTFS); copy files into TFS",
            "Läser diskens andra partitioner (FAT, exFAT, ext4, NTFS); kopierar filer till TFS",
        ),
        Msg::ForeignUnavailable => (
            "No disk with other partitions to read",
            "Ingen disk med andra partitioner att läsa",
        ),
        Msg::ArgScript => ("<file> [arguments]", "<fil> [argument]"),
        Msg::HelpRhai => (
            "Run a Rhai script (no files, network or other programs; limited time and memory)",
            "Kör ett Rhai-skript (inga filer, nät eller andra program; begränsad tid och minne)",
        ),
        Msg::RhaiUnavailable => (
            "Scripts need the file service and the script runner",
            "Skript behöver filtjänsten och skriptköraren",
        ),
        Msg::HelpVer => ("Show system version", "Visar systemversion"),
        Msg::HelpTime => ("Show date and time", "Visar datum och tid"),
        Msg::HelpWhoami => ("Who are you?", "Vem är du?"),
        Msg::HelpHistory => (
            "Show previous commands (arrow keys browse)",
            "Visar tidigare kommandon (piltangenter bläddrar)",
        ),
        Msg::HelpLang => ("Change display language", "Byter språk"),
        Msg::HelpReboot => ("Restart the computer", "Startar om datorn"),
        Msg::HelpShutdown => ("Turn the computer off", "Stänger av datorn"),
        Msg::HelpUptime => ("Show time since start", "Visar tid sedan start"),
        Msg::HelpSleep => ("Wait a number of seconds", "Väntar ett antal sekunder"),
        Msg::HelpExit => ("Start a fresh shell", "Startar ett nytt skal"),
        Msg::Version => ("version", "version"),
        Msg::UnameNote => (
            "(Rust, own kernel, shell in user mode)",
            "(Rust, egen kärna, skal i användarläge)",
        ),
        Msg::WhoamiNote => (
            "(there are no other users yet. You own everything here, as it should be.)",
            "(det finns inga andra användare än. Du äger allt här, precis som det ska vara.)",
        ),
        Msg::NoClock => (
            "No real-time clock reading.",
            "Realtidsklockan gick inte att läsa.",
        ),
        Msg::FromNetwork => (" (from the network)", " (från nätet)"),
        Msg::Language => ("Language:", "Språk:"),
        Msg::UnknownLanguage => ("Unknown language:", "Okänt språk:"),
        Msg::Available => ("Available:", "Tillgängliga:"),
        Msg::Rebooting => ("Restarting...", "Startar om..."),
        Msg::ShuttingDown => ("Shutting down. Bye!", "Stänger av. Hej då!"),
        Msg::Uptime => ("Up:", "Igång:"),
        Msg::FsUnavailable => (
            "File service unavailable",
            "Filtjänsten är inte tillgänglig",
        ),
        Msg::BootTestOnly => (
            "runs only as a test case on the boot line:",
            "körs bara som testfall på bootraden:",
        ),
        Msg::HelpInstall => (
            "Install Toren OS on the disk (lists it and shows a code first; erasing needs the code typed)",
            "Installerar Toren OS på disken (listar den och visar en kod först; radering kräver att koden skrivs)",
        ),
        Msg::HelpUpdate => (
            "Update the Toren OS on the disk from a USB stick, keeping the files (asks for a code first). `check`: is there a newer version? `get`: download it",
            "Uppdaterar Toren OS på disken från en USB-sticka och behåller filerna (ber om en kod först). `check`: finns det en nyare version? `get`: hämta den",
        ),
        Msg::InstallElsewhere => (
            "This boot only updates. To install and erase the disk, restart and choose \"Install Toren OS\" in the boot menu.",
            "Den här starten kan bara uppdatera. För att installera och radera disken: starta om och välj \"Install Toren OS\" i startmenyn.",
        ),
        Msg::InstallFromStick => (
            "Toren is installed from its USB stick or CD: start the computer from it and choose \"Install Toren OS\" in the boot menu.",
            "Toren installeras från sin USB-sticka eller cd: starta datorn från den och välj \"Install Toren OS\" i startmenyn.",
        ),
        Msg::UpdateElsewhere => (
            "Toren is updated from a USB stick with the new version: start the computer from it and choose \"Update Toren OS\" in the boot menu.",
            "Toren uppdateras från en USB-sticka med den nya versionen: starta datorn från den och välj \"Update Toren OS\" i startmenyn.",
        ),
        Msg::UpdateLooking => (
            "Looking for the file toren.update on the USB sticks. USB keyboards and mice stop until it has been read...",
            "Letar efter filen toren.update på USB-stickorna. USB-tangentbord och USB-möss står stilla tills den är läst...",
        ),
        Msg::UpdateNoFile => (
            "No USB stick has a file named toren.update, so there is nothing to install. The file must be in the stick's top folder.",
            "Ingen USB-sticka har en fil som heter toren.update, så det finns inget att installera. Filen ska ligga överst på stickan, inte i en mapp.",
        ),
        Msg::UpdateFailed => ("Not updated", "Inte uppdaterad"),
        Msg::ArgUpdate => ("[check | get | code]", "[check | get | kod]"),
        Msg::UpdateAsking => (
            "Asking GitHub, which sees this computer's internet address but not which version it has...",
            "Frågar GitHub, som ser datorns internetadress men inte vilken version den har...",
        ),
        Msg::UpdateLatest => (
            "This is the latest version.",
            "Det här är den senaste versionen.",
        ),
        Msg::UpdateNewer => (
            "That version is newer than this one. `update get` downloads it, and asks before anything is installed.",
            "Den versionen är nyare än den här. `update get` hämtar den, och frågar innan något installeras.",
        ),
        Msg::UpdateGetting => ("Downloading", "Hämtar"),
        Msg::UpdateStale => (
            "No newer version was found, but the answer is more than 7 days old. There may be one that somebody is hiding.",
            "Ingen nyare version hittades, men svaret är mer än 7 dagar gammalt. Det kan finnas en som någon döljer.",
        ),
        Msg::UpdateUnusable => (
            "The answer cannot be trusted: it is not signed as it should be, or this computer's clock is wrong.",
            "Svaret går inte att lita på: det är inte rätt signerat, eller så går datorns klocka fel.",
        ),
        Msg::UpdateNoKey => (
            "This Toren cannot check for new versions yet.",
            "Den här versionen av Toren kan inte leta efter nya versioner än.",
        ),
        Msg::ArgCode => ("[code]", "[kod]"),
        Msg::InstallFailed => (
            "Could not run the installer:",
            "Kunde inte köra installationsprogrammet:",
        ),
        Msg::TimerCalibration => ("Timer calibration", "Timerkalibrering"),
        Msg::ProgramEnded => ("The program ended:", "Programmet avslutades:"),
        Msg::Cancelled => ("Cancelled.", "Avbrutet."),
        Msg::NoPower => (
            "No right to power off or restart.",
            "Ingen rätt att stänga av eller starta om.",
        ),
        Msg::HelpNet => ("Show the network connection", "Visar nätverksanslutningen"),
        Msg::HelpPing => (
            "Check that a machine answers over the network",
            "Kollar att en dator svarar över nätverket",
        ),
        Msg::ArgHost => ("<address or name>", "<adress eller namn>"),
        Msg::NoNet => (
            "The network service is not available",
            "Nätverkstjänsten är inte tillgänglig",
        ),
        Msg::NetNoDevice => (
            "No network device that Toren has a driver for",
            "Ingen nätverksenhet som Toren har en drivrutin för",
        ),
        Msg::NetNoCarrier => (
            "No connection: is the cable in?",
            "Ingen anslutning: sitter kabeln i?",
        ),
        Msg::NetConfiguring => (
            "Connected, waiting for an address",
            "Ansluten, väntar på en adress",
        ),
        Msg::NetOnline => ("Online", "Uppkopplad"),
        Msg::NetCard => ("Card   ", "Kort     "),
        Msg::NetIp => ("Address", "Adress   "),
        Msg::NetRouter => ("Router ", "Router   "),
        Msg::NetDns => ("Names  ", "Namnserv."),
        Msg::NetOffline => ("not connected", "inte uppkopplad"),
        Msg::NetBusy => (
            "too many network requests at once",
            "för många nätverksfrågor samtidigt",
        ),
        Msg::NetTimeout => ("no answer", "inget svar"),
        Msg::NetNoNameServer => (
            "no answer from the name servers",
            "inget svar från namnservrarna",
        ),
        Msg::NetBadName => (
            "not an address or a name (an address looks like 1.1.1.1)",
            "varken en adress eller ett namn (en adress ser ut som 1.1.1.1)",
        ),
        Msg::NetNotFound => ("no such name", "namnet finns inte"),
        Msg::NetAddress => (
            "not the address of one machine",
            "inte en enskild dators adress",
        ),
        Msg::NetRight => ("not allowed", "inte tillåtet"),
        Msg::NetRefused => (
            "the machine refuses the connection",
            "datorn nekar anslutningen",
        ),
        Msg::NetReset => ("the connection broke", "anslutningen bröts"),
        Msg::HelpFetch => (
            "Show a web page as it is sent",
            "Visar en webbsida som den skickas",
        ),
        Msg::ArgPage => ("<address of a page>", "<adress till en sida>"),
        Msg::TlsUntrusted => (
            "nobody that Toren trusts vouches for this machine",
            "ingen som Toren litar på går i god för datorn",
        ),
        Msg::TlsOtherName => (
            "the machine has another name in its certificate",
            "datorn har ett annat namn i sitt certifikat",
        ),
        Msg::TlsTime => (
            "the certificate is not valid today, or the clock here is wrong",
            "certifikatet gäller inte idag, eller så går klockan här fel",
        ),
        Msg::TlsCertificate => (
            "the machine's certificate cannot be used",
            "datorns certifikat går inte att använda",
        ),
        Msg::TlsIncompatible => (
            "the machine has no encryption that is good enough (TLS 1.3)",
            "datorn har ingen kryptering som duger (TLS 1.3)",
        ),
        Msg::TlsBroken => (
            "the encrypted connection broke, or somebody changed it on the way",
            "den krypterade anslutningen bröts, eller så ändrade någon den på vägen",
        ),
        Msg::TlsCut => (
            "the connection ended early, so the end of the page may be missing",
            "anslutningen tog slut för tidigt, så slutet av sidan kan saknas",
        ),
        Msg::HelpApps => (
            "Linux apps from Flathub: find, install, start and remove them",
            "Linux-appar från Flathub: sök, installera, starta och ta bort",
        ),
        Msg::ArgApps => (
            "list | find <text> | install <app> | update | run <app> | log [app] | remove <app>",
            "list | find <text> | install <app> | update | run <app> | log [app] | remove <app>",
        ),
        Msg::AppsMarks => (
            "+ Flathub has confirmed who publishes the app, ? it has not, (!) no longer maintained",
            "+ Flathub har bekräftat vem som ger ut appen, ? inte bekräftat, (!) underhålls inte längre",
        ),
        Msg::AppsNone => ("nothing found", "inget hittades"),
        Msg::AppsThere => (
            "the newest version is already installed",
            "den nyaste versionen är redan installerad",
        ),
        Msg::AppsDone => ("installed", "installerad"),
        Msg::AppsRemoved => ("removed", "borttagen"),
        Msg::AppsUpdated => (
            "all have their newest version; what is open changes when it is started again",
            "alla har sin nyaste version; det som är öppet byts när det startas igen",
        ),
        Msg::AppsServer => (
            "Flathub does not answer as it should",
            "Flathub svarar inte som det ska",
        ),
        Msg::AppsDisk => ("the disk", "disken"),
        Msg::AppsRepository => (
            "what Flathub sent is not right, and nothing was installed",
            "det som Flathub skickade stämmer inte, och inget installerades",
        ),
        Msg::AppsOld => (
            "Flathub sent an older list than before, and it is not used",
            "Flathub skickade en äldre lista än förut, och den används inte",
        ),
        Msg::AppsUnknown => (
            "no such app; look for its name with `apps find`",
            "appen finns inte; sök efter namnet med `apps find`",
        ),
        Msg::AppsNotInstalled => ("not installed", "inte installerad"),
        Msg::AppsIncomplete => (
            "the app fetches the rest of itself from its maker, which Toren cannot do yet",
            "appen hämtar resten av sig själv från tillverkaren, vilket Toren inte klarar än",
        ),
        Msg::AppsNoSpace => (
            "too little space on the disk, missing MB:",
            "för lite plats på disken, det saknas MB:",
        ),
        Msg::AppsNoMemory => (
            "not enough memory; close a few programs and try again",
            "minnet räcker inte; stäng några program och försök igen",
        ),
        Msg::HelpUdp => (
            "Send a text in one UDP packet and show the answers",
            "Skickar en text i ett UDP-paket och visar svaren",
        ),
        Msg::ArgUdp => (
            "<address or name>:<port> <text>",
            "<adress eller namn>:<port> <text>",
        ),
        Msg::NetTooLong => ("too long for one packet", "för långt för ett paket"),
        Msg::ArgSound => ("[0-100 | on | off | test]", "[0-100 | on | off | test]"),
        Msg::HelpSound => (
            "Show or set the volume, or play a tone",
            "Visar eller ändrar volymen, eller spelar en ton",
        ),
        Msg::HelpGraphics => (
            "Try the way to the graphics card that Toren lends to its graphics guest",
            "Provar vägen till grafikkortet som Toren lånar ut till sin grafikgäst",
        ),
        Msg::NoGraphics => (
            "There is no graphics card that Toren can lend",
            "Det finns inget grafikkort som Toren kan låna ut",
        ),
        Msg::GraphicsOff => (
            "Toren has a graphics card to lend, but no graphics guest runs",
            "Toren har ett grafikkort att låna ut, men ingen grafikgäst är igång",
        ),
        Msg::GraphicsBroken => (
            "The graphics guest does not answer as it should",
            "Grafikgästen svarar inte som den ska",
        ),
        Msg::GraphicsAnswers => ("The graphics guest answers", "Grafikgästen svarar"),
        Msg::GraphicsOpen => ("to open the card", "att öppna kortet"),
        Msg::GraphicsTurn => (
            "there and back, on average (the worst)",
            "fram och tillbaka, i snitt (det sämsta)",
        ),
        Msg::GraphicsMemory => ("to take memory back", "att ta tillbaka minne"),
        Msg::NoSound => (
            "There is no sound: no sound controller that Toren can use",
            "Det finns inget ljud: ingen ljudkrets som Toren kan använda",
        ),
        Msg::SoundBroken => (
            "The sound service does not answer",
            "Ljudtjänsten svarar inte",
        ),
        Msg::SoundUsage => (
            "Say how loud from 0 to 100, or on, off or test",
            "Ange hur högt från 0 till 100, eller on, off eller test",
        ),
        Msg::SoundVolume => ("Volume", "Volym"),
        Msg::SoundOff => ("off", "av"),
        Msg::SoundTest => (
            "Playing a tone for 5 seconds, a lower one at the left and a higher one at the right",
            "Spelar en ton i 5 sekunder, en lägre till vänster och en högre till höger",
        ),
        Msg::HelpWifi => ("Join a Wi-Fi network", "Ansluter till ett trådlöst nätverk"),
        Msg::ArgWifi => (
            "[network | --hidden <network> | --scan | --leave | --list | --forget <network>]",
            "[nätverk | --hidden <nätverk> | --scan | --leave | --list | --forget <nätverk>]",
        ),
        Msg::NoWifi => (
            "No Wi-Fi: this start of Toren has no driver VM",
            "Inget Wi-Fi: den här starten av Toren har ingen drivrutins-VM",
        ),
        Msg::WifiBroken => (
            "The driver VM does not answer",
            "Drivrutins-VM:en svarar inte",
        ),
        Msg::WifiRemember => (
            "Remember this network? [y/N] ",
            "Ska Toren minnas nätverket? [j/N] ",
        ),
        Msg::WifiRemembered => (
            "Remembered. Toren joins it by itself after a start",
            "Sparat. Toren ansluter själv efter en start",
        ),
        Msg::WifiReadable => (
            "This disk is not encrypted: whoever takes it can read a saved password",
            "Disken är inte krypterad: den som tar den kan läsa ett sparat lösenord",
        ),
        Msg::WifiNoDisk => (
            "Not remembered: Toren runs without a disk, and forgets everything at power off",
            "Sparas inte: Toren körs utan disk och glömmer allt när datorn stängs av",
        ),
        Msg::WifiOpen => (
            "Not remembered: without a password, anybody can have a network of that name",
            "Sparas inte: utan lösenord kan vem som helst ha ett nätverk med det namnet",
        ),
        Msg::WifiFull => (
            "Toren remembers 16 networks already. Remove one with: wifi --forget <network>",
            "Toren minns redan 16 nätverk. Ta bort ett med: wifi --forget <nätverk>",
        ),
        Msg::WifiUnknown => (
            "Toren does not remember a network of that name",
            "Toren minns inget nätverk med det namnet",
        ),
        Msg::WifiNotSaved => (
            "The remembered networks cannot be reached: the disk is locked or does not answer",
            "De sparade nätverken går inte att nå: disken är låst eller svarar inte",
        ),
        Msg::WifiNone => ("Toren remembers no networks", "Toren minns inga nätverk"),
        Msg::WifiForgotten => ("Forgotten", "Borttaget"),
        Msg::WifiMayHide => (
            "If it hides its name: wifi --hidden <network>. See those in reach with: wifi --scan",
            "Om det döljer sitt namn: wifi --hidden <nätverk>. Se de som finns här med: wifi --scan",
        ),
        Msg::WifiScanning => (
            "Looking for networks... (Ctrl+C stops waiting)",
            "Letar efter nätverk... (Ctrl+C slutar vänta)",
        ),
        Msg::WifiNothing => ("No networks in reach", "Inga nätverk hittas här"),
        Msg::WifiNoPassword => ("open, no password", "öppet, inget lösenord"),
        Msg::WifiOtherLogin => (
            "Toren cannot log in to this kind",
            "Toren kan inte logga in på den här sorten",
        ),
        Msg::WifiPassword => (
            "Password (Enter alone for an open network): ",
            "Lösenord (bara Enter för ett öppet nätverk): ",
        ),
        Msg::WifiJoining => (
            "Connecting... (Ctrl+C stops waiting)",
            "Ansluter... (Ctrl+C slutar vänta)",
        ),
        Msg::WifiStillJoining => ("Still connecting", "Ansluter fortfarande"),
        Msg::WifiStarting => (
            "The driver VM has not started yet",
            "Drivrutins-VM:en har inte startat än",
        ),
        Msg::WifiJoined => ("Connected", "Ansluten"),
        Msg::WifiCable => (
            "The traffic takes the network cable",
            "Trafiken går genom nätverkskabeln",
        ),
        Msg::WifiWrongPassword => ("Wrong password", "Fel lösenord"),
        Msg::WifiNotFound => ("No such network in reach", "Nätverket hittas inte här"),
        Msg::WifiBadRequest => (
            "A name has at most 32 bytes, a password 8 to 63 characters (no å, ä, ö)",
            "Ett namn har högst 32 byte, ett lösenord 8 till 63 tecken (inte å, ä, ö)",
        ),
        Msg::WifiNoCard => (
            "The driver VM finds no Wi-Fi card that it can use",
            "Drivrutins-VM:en hittar inget Wi-Fi-kort som den kan använda",
        ),
        Msg::WifiLost => (
            "Linux in the driver VM ended and was started again, so no network is joined. Join one with: wifi <network>",
            "Linux i drivrutins-VM:en dog och startades om, så inget nätverk är anslutet. Anslut med: wifi <nätverk>",
        ),
        Msg::WifiIdle => (
            "The Wi-Fi card is ready. Join a network with: wifi <network>",
            "Wi-Fi-kortet är redo. Anslut till ett nätverk med: wifi <nätverk>",
        ),
        Msg::HelpRun => (
            "Start a program in user mode",
            "Startar ett program i användarläge",
        ),
        Msg::ArgProgram => ("<program> [arguments]", "<program> [argument]"),
        Msg::HelpLinux => ("Run a program for Linux", "Kör ett program för Linux"),
        Msg::ArgLinux => (
            "[--home] [--listen] <program> [arguments]   (--home: it may also reach your home network, --listen: others may connect to it)",
            "[--home] [--listen] <program> [argument]   (--home: det får även nå ditt hemnätverk, --listen: andra får ansluta till det)",
        ),
        Msg::LinuxFailed => (
            "Could not start the Linux program",
            "Linux-programmet kunde inte startas",
        ),
        Msg::HelpPair => (
            "Start two programs sharing a new endpoint",
            "Startar två program som delar en ny endpoint",
        ),
        Msg::ArgPair => ("<service> <server> <client>", "<tjänst> <server> <klient>"),
        Msg::HelpDriver => (
            "Assign or revoke a PCI device capability",
            "Tilldela eller återkalla en PCI-enhetsrättighet",
        ),
        Msg::HelpDisplay => (
            "Start a program that owns the screen until it ends",
            "Startar ett program som äger skärmen tills det avslutas",
        ),
        Msg::HelpSession => (
            "Start a compositor with the screen and its clients, one endpoint each",
            "Startar en compositor med skärmen och dess klienter, en endpoint var",
        ),
        Msg::ArgSession => (
            "[--desktop] <compositor> <client>...",
            "[--desktop] <compositor> <klient>...",
        ),
        Msg::HelpKeymap => ("Change keyboard layout", "Byter tangentbordslayout"),
        Msg::HelpKeytest => (
            "Show what each key sends (30 seconds, Ctrl+C stops)",
            "Visar vad varje tangent skickar (30 sekunder, Ctrl+C avbryter)",
        ),
        Msg::KeytestStart => (
            "Press keys: each one is shown as the console sees it. Ctrl+C or 30 seconds ends the test.",
            "Tryck på tangenter: var och en visas som konsolen ser den. Ctrl+C eller 30 sekunder avslutar testet.",
        ),
        Msg::KeytestKey => ("shell gets", "skalet får"),
        Msg::KeytestEnd => ("Key test ended.", "Tangenttestet är slut."),
        Msg::HelpTheme => (
            "List or choose the desktop theme",
            "Listar eller väljer skrivbordstema",
        ),
        Msg::HelpSettings => (
            "Show or change settings",
            "Visar eller ändrar inställningar",
        ),
        Msg::NoSettings => (
            "The settings service is not available",
            "Inställningstjänsten är inte tillgänglig",
        ),
        Msg::SettingsSaved => ("Saved:", "Sparat:"),
        Msg::SettingsAsks => (
            "Not saved yet: this is less protection. Press Ctrl+Alt+Del on the desktop within two minutes to allow it",
            "Inte sparat än: det ger svagare skydd. Tryck Ctrl+Alt+Del på skrivbordet inom två minuter för att tillåta det",
        ),
        Msg::SettingsReset => ("Reset to default:", "Återställt till standard:"),
        Msg::ThemeUnused => ("Not applied", "Används inte"),
        Msg::ThemeMalformed => ("Invalid theme document", "Ogiltig temafil"),
        Msg::ThemeChecked => ("Theme valid", "Temat är giltigt"),
        Msg::ThemeMissing => ("Theme file not found", "Temafilen saknas"),
        Msg::ThemeDeleted => ("Theme deleted", "Temat raderat"),
        Msg::ThemeReplaced => ("Theme replaced", "Temat ersatt"),
        Msg::ThemeFull => (
            "Saved theme limit reached",
            "Gränsen för sparade teman är nådd",
        ),
        Msg::ThemeSaved => ("Saved themes", "Sparade teman"),
        Msg::ThemeExists => ("Theme file already exists", "Temafilen finns redan"),
        Msg::ThemeInvalid => (
            "Invalid theme or unknown key at line",
            "Ogiltigt tema eller okänd nyckel på rad",
        ),
        Msg::ThemeClamped => ("Clamped", "Justerat"),
        Msg::ThemeApplied => ("Theme applied", "Temat aktiverat"),
        Msg::ThemeTried => ("Shown for 15 seconds:", "Visas i 15 sekunder:"),
        Msg::ThemeExported => ("Theme exported", "Temat exporterat"),
        Msg::ThemeContrast => (
            "Insufficient contrast. Check theme overrides.",
            "För låg kontrast. Kontrollera temats färgval.",
        ),
        Msg::ThemeReserved => (
            "Too close to the reserved system colour.",
            "För nära systemets reserverade säkerhetsfärg.",
        ),
        Msg::SettingsFailed => (
            "Settings request failed",
            "Begäran till inställningarna misslyckades",
        ),
        Msg::SettingsDesktopOnly => (
            "The desktop layout is changed on the desktop (drag, or the Apps menu)",
            "Skrivbordslayouten ändras på skrivbordet (dra, eller via Apps-menyn)",
        ),
        Msg::SettingsChangedMark => ("* = changed from the default", "* = ändrad från standard"),
        Msg::UnknownTheme => (
            "Unknown theme (see 'theme list'):",
            "Okänt tema (se 'theme list'):",
        ),
        Msg::UnknownSetting => (
            "Unknown setting (see 'settings'):",
            "Okänd inställning (se 'settings'):",
        ),
        Msg::InvalidValue => ("Invalid value:", "Ogiltigt värde:"),
        Msg::HelpLocale => (
            "Show language, keyboard and time zone",
            "Visar språk, tangentbord och tidszon",
        ),
        Msg::RunStarted => ("Started process", "Startade process"),
        Msg::RunUnknown => ("Unknown program", "Okänt program"),
        Msg::RunFailed => (
            "Could not start the program",
            "Kunde inte starta programmet",
        ),
        Msg::RunPrograms => ("Programs", "Program"),
        Msg::Keyboard => ("Keyboard:", "Tangentbord:"),
        Msg::UnknownKeymap => ("Unknown keyboard layout:", "Okänd tangentbordslayout:"),
        Msg::KeymapSe => ("Swedish", "svenskt"),
        Msg::KeymapUs => ("US English", "amerikanskt"),
        Msg::TimeZone => ("Time zone:", "Tidszon:"),
        Msg::TimeZoneUtc => (
            "UTC (another: settings set locale.timezone Europe/Stockholm)",
            "UTC (en annan: settings set locale.timezone Europe/Stockholm)",
        ),
        Msg::NoLauncher => (
            "No right to start programs.",
            "Ingen rätt att starta program.",
        ),
        Msg::ScreenBusy => ("The screen is already in use.", "Skärmen används redan."),
        Msg::NoScreen => ("There is no screen.", "Det finns ingen skärm."),
        Msg::PciInvalid => ("Invalid PCI address", "Ogiltig PCI-adress"),
        Msg::PciRevoked => ("PCI device revoked", "PCI-enheten återkallad"),
        Msg::PciNoAssignment => ("No active PCI assignment", "Ingen aktiv PCI-tilldelning"),
        Msg::PciBusy => (
            "The PCI device is busy or not usable",
            "PCI-enheten är upptagen eller går inte att använda",
        ),
        Msg::NoSystemInfo => (
            "No right to read system information.",
            "Ingen rätt att läsa systeminformation.",
        ),
        Msg::Truncated => (
            "(cut: the answer did not fit)",
            "(avkortat: svaret fick inte plats)",
        ),
        Msg::HelpMem => (
            "Show memory (-v: all regions)",
            "Visar minne (-v: alla regioner)",
        ),
        Msg::HelpCpu => ("Show processor", "Visar processor"),
        Msg::HelpPools => ("Show memory pools", "Visar minnespooler"),
        Msg::HelpSecurity => (
            "Show which protections are active",
            "Visar vilka skydd som är aktiva",
        ),
        Msg::HelpAcpi => (
            "List ACPI tables (hardware description)",
            "Listar ACPI-tabeller (maskinens beskrivning)",
        ),
        Msg::HelpPs => ("List processes and threads", "Listar processer och trådar"),
        Msg::HelpHwinfo => (
            "Show a one-screen hardware report (docs/HARDWARE.md)",
            "Visar en hårdvarurapport på en skärm (docs/HARDWARE.md)",
        ),
        Msg::HelpCap => (
            "Capabilities each process holds now (rights, origin)",
            "Capabilities som varje process har just nu (rättigheter, ursprung)",
        ),
        Msg::HelpIrq => (
            "Interrupts per processor core",
            "Avbrott per processorkärna",
        ),
        Msg::HelpLog => (
            "Show events and crashes, or the system or hardware log",
            "Visar händelser och krascher, eller system- eller hårdvaruloggen",
        ),
        Msg::MemPhysTotal => ("Physical RAM (managed):", "Fysiskt RAM (hanterat):"),
        Msg::MemFree => ("Free RAM:", "Ledigt RAM:"),
        Msg::MemUsed => ("Used:", "Använt:"),
        Msg::MemPromised => ("more is promised", "till är utlovat"),
        Msg::MemPrograms => ("  programs:", "  program:"),
        Msg::MemSystem => ("  Toren itself:", "  Toren självt:"),
        Msg::MemOfWhichPrograms => ("    system programs:", "    systemprogram:"),
        Msg::MemReserve => ("reserved for Toren", "reserverat för Toren"),
        Msg::MemSwap => ("Swap on the disk:", "Växling på disken:"),
        Msg::MemSwapUsed => ("used", "används"),
        Msg::MemStowed => ("  of programs:", "  från program:"),
        Msg::MemStowedWhere => ("compressed or there", "komprimerat eller där"),
        Msg::MemHeap => ("Kernel heap:", "Kärnans heap:"),
        Msg::MemOfWhichUsed => ("used", "använt"),
        Msg::MemPageTables => ("Page tables:", "Sidtabeller:"),
        Msg::MemHugePages => ("large pages (2 MiB)", "stora sidor (2 MiB)"),
        Msg::MemSlab => ("Slab caches:", "Slab-cachar:"),
        Msg::MemSlabObjects => ("objects in use", "objekt används"),
        Msg::MemBuddy => ("Free blocks per size:", "Lediga block per storlek:"),
        Msg::MemSlabClasses => (
            "Slab caches per size (in use / capacity):",
            "Slab-cachar per storlek (används / kapacitet):",
        ),
        Msg::NoMemmap => (
            "No memory map from the bootloader.",
            "Ingen minneskarta från bootladdaren.",
        ),
        Msg::MemRegions => (
            "regions in the memory map ('mem -v' shows all)",
            "regioner i minneskartan ('mem -v' visar alla)",
        ),
        Msg::MemUsable => ("free", "ledigt"),
        Msg::MemReserved => ("reserved", "reserverat"),
        Msg::MemAcpiReclaim => ("ACPI (reclaimable)", "ACPI (återvinningsbart)"),
        Msg::MemAcpiNvs => ("ACPI NVS", "ACPI NVS"),
        Msg::MemBad => ("bad", "trasigt"),
        Msg::MemBootloader => ("bootloader (reclaimable)", "bootladdare (återvinningsbart)"),
        Msg::MemBootloaderReclaimed => (
            "bootloader (reclaimed, now free RAM)",
            "bootladdare (återtaget, nu ledigt RAM)",
        ),
        Msg::MemKernelModules => ("kernel and modules", "kärna och moduler"),
        Msg::MemFramebuffer => ("framebuffer", "bildbuffert"),
        Msg::MemUnknown => ("unknown", "okänt"),
        Msg::Architecture => ("Architecture:", "Arkitektur:"),
        Msg::Processor => ("Processor:", "Processor:"),
        Msg::CpuCores => ("Cores:", "Kärnor:"),
        Msg::CpuRunning => ("RUNNING", "KÖR"),
        // How fast the processor ran before Toren asked for its highest speed, and what was asked for.
        Msg::CpuAtStart => ("AT START", "VID START"),
        Msg::CpuAsked => ("ASKED", "BEGÄRT"),
        Msg::PoolSystem => ("System RAM", "Systemminne"),
        Msg::PoolFramebuffer => ("Framebuffer", "Bildbuffert"),
        Msg::PoolNote => (
            "Only the system pool has an allocator so far. Graphics drivers add VRAM pools later.",
            "Bara systempoolen har en allokator än. Grafikdrivrutiner lägger till VRAM-pooler senare.",
        ),
        Msg::SecOn => ("on", "på"),
        Msg::SecOff => ("off", "av"),
        Msg::SecUnsupported => (
            "not supported by this CPU",
            "stöds inte av den här processorn",
        ),
        Msg::SecWx => (
            "Virtual W^X (no mapping both writable and executable)",
            "Virtuell W^X (ingen mappning skrivbar och körbar)",
        ),
        Msg::SecWxPhys => (
            "Physical W^X (no code page writable via any alias)",
            "Fysisk W^X (ingen kodsida skrivbar via alias)",
        ),
        Msg::SecExecPages => ("executable pages", "körbara sidor"),
        Msg::SecMappings => ("mappings checked", "mappningar kontrollerade"),
        Msg::SecNx => (
            "NX (data cannot be executed)",
            "NX (data går inte att köra)",
        ),
        Msg::SecWp => (
            "WP (read-only applies to the kernel too)",
            "WP (skrivskydd gäller även kärnan)",
        ),
        Msg::SecSmep => (
            "SMEP (kernel never runs user code)",
            "SMEP (kärnan kör aldrig användarkod)",
        ),
        Msg::SecSmap => (
            "SMAP (kernel never reads user memory by accident)",
            "SMAP (kärnan läser aldrig användarminne av misstag)",
        ),
        Msg::SecUmip => (
            "UMIP (hides kernel addresses from programs)",
            "UMIP (döljer kärnadresser för program)",
        ),
        Msg::SecIsolation => (
            "Page table isolation (against Meltdown)",
            "Skilda sidtabeller (mot Meltdown)",
        ),
        Msg::SecIsolationNotNeeded => (
            "not needed by this processor",
            "behövs inte på den här processorn",
        ),
        Msg::SecIsolationMissing => (
            "MISSING, programs can read all memory",
            "SAKNAS, program kan läsa allt minne",
        ),
        Msg::SecThreads => (
            "Threads of one core (SMT) kept apart",
            "Trådar på samma kärna (SMT) hålls isär",
        ),
        Msg::SecThreadsRest => (
            "on (one works, the other rests)",
            "på (en arbetar, den andra vilar)",
        ),
        Msg::SecThreadsShared => ("NO, both work", "NEJ, båda arbetar"),
        Msg::SecThreadsApart => (
            "on (both work, on one program at a time)",
            "på (båda arbetar, med ett program i taget)",
        ),
        Msg::SecThreadsGuard => (
            "web pages and virtual machines, not other programs",
            "webbsidor och virtuella maskiner, inte andra program",
        ),
        Msg::SecThreadsGuardFew => (
            "virtual machines only, this computer has too few cores for web pages",
            "bara virtuella maskiner, datorn har för få kärnor för webbsidor",
        ),
        Msg::SecThreadsLeak => (
            "; this processor leaks between them",
            "; processorn läcker mellan dem",
        ),
        Msg::SecThreadsNone => (
            "not needed, one thread per core",
            "behövs inte, en tråd per kärna",
        ),
        Msg::SecBarrier => (
            "Barrier between programs (IBPB)",
            "Spärr mellan program (IBPB)",
        ),
        Msg::SecBarrierOff => (
            "NO, turned off in the settings",
            "NEJ, avstängd i inställningarna",
        ),
        Msg::SecBarrierNone => ("NO, the processor has none", "NEJ, processorn har ingen"),
        Msg::SecBranches => (
            "Kernel kept from Spectre v2",
            "Kärnan skyddad mot Spectre v2",
        ),
        Msg::SecBranchesAll => (
            "on for all programs, at each entry",
            "på för alla program, vid varje inträde",
        ),
        Msg::SecBranchesAlways => (
            "on for all programs, by the processor itself",
            "på för alla program, av processorn själv",
        ),
        Msg::SecBranchesGuard => (
            "on for Linux and Windows programs and virtual machines",
            "på för Linux- och Windowsprogram och virtuella maskiner",
        ),
        Msg::SecBranchesOff => (
            "NO, turned off in the settings",
            "NEJ, avstängt i inställningarna",
        ),
        Msg::SecBuffers => (
            "Processor's buffers cleared (VERW)",
            "Processorns buffertar töms (VERW)",
        ),
        Msg::SecBuffersLeft => (
            "NO, the computer needs newer firmware (BIOS)",
            "NEJ, datorn behöver nyare firmware (BIOS)",
        ),
        Msg::SecDivider => (
            "Nothing left of others' divisions",
            "Inget kvar av andras divisioner",
        ),
        Msg::SecDividerLeft => (
            "NO, Toren cannot prevent it here",
            "NEJ, Toren kan inte hindra det här",
        ),
        Msg::SecBranchesNone => ("NO, the processor has none", "NEJ, processorn har inget"),
        Msg::SecThreadsUnknown => (
            "unknown, the processor does not say",
            "okänt, processorn säger inget om det",
        ),
        Msg::SecKaslr => (
            "KASLR (kernel at a random address)",
            "KASLR (kärnan på slumpad adress)",
        ),
        Msg::SecGuard => ("Guard pages (stacks, heap)", "Skyddssidor (stackar, heap)"),
        Msg::SecZero => (
            "Zeroing (pages on alloc, heap on free)",
            "Nollställning (sidor vid allokering, heap vid free)",
        ),
        Msg::SecRandom => (
            "Hardware random numbers (RDRAND)",
            "Slumptal från hårdvaran (RDRAND)",
        ),
        Msg::SecRandomWeak => (
            "missing, using timer (weak)",
            "saknas, använder timer (svagt)",
        ),
        Msg::SecIommu => ("IOMMU (protection against DMA)", "IOMMU (skydd mot DMA)"),
        Msg::SecIommuInterrupts => (
            "IOMMU (protection against false interrupts)",
            "IOMMU (skydd mot falska avbrott)",
        ),
        Msg::SecIommuOff => ("found, off (see hwinfo)", "finns, av (se hwinfo)"),
        Msg::SecIommuPartly => (
            "on for some devices (see hwinfo)",
            "på för en del enheter (se hwinfo)",
        ),
        Msg::SecIommuStopped => ("stopped accesses", "stoppade åtkomster"),
        Msg::SecIommuNone => ("not found", "saknas"),
        Msg::SecCard => (
            "Network card in the driver VM",
            "Nätverkskort i drivrutins-VM:en",
        ),
        Msg::SecCardAll => (
            "less protected: it reaches all memory (see hwinfo)",
            "mindre skyddat: det når allt minne (se hwinfo)",
        ),
        Msg::SecCardPart => ("less protected (see hwinfo)", "mindre skyddat (se hwinfo)"),
        Msg::SecTier => ("Security tier (ADR-0026)", "Säkerhetsnivå (ADR-0026)"),
        Msg::SecTierNoIommu => ("Basic: no IOMMU", "Basic: ingen IOMMU"),
        Msg::SecTierIommuOff => ("Basic: IOMMU off", "Basic: IOMMU av"),
        Msg::SecTierIommuPartly => ("Basic: IOMMU partly on", "Basic: IOMMU delvis på"),
        Msg::SecTierInterrupts => (
            "Basic: IOMMU does not check all interrupts",
            "Basic: IOMMU kontrollerar inte alla avbrott",
        ),
        Msg::SecTierNoTpm => (
            "Basic: TPM and Secure Boot not used yet",
            "Basic: TPM och Secure Boot används inte än",
        ),
        Msg::SecMemEnc => ("Memory encryption", "Minneskryptering"),
        Msg::SecMemEncSupported => (
            "supported by CPU, not enabled yet",
            "stöds av CPU:n, inte påslagen än",
        ),
        Msg::SecMemEncNone => (
            "not supported by this CPU",
            "stöds inte av den här processorn",
        ),
        Msg::SecViolations => ("violations", "brott"),
        Msg::Violated => ("VIOLATED", "BRUTET"),
        Msg::DmaOrphan => ("orphaned DMA", "kvarhållen DMA"),
        Msg::DmaOrphanPages => ("pages", "sidor"),
        Msg::DmaOrphanDrain => (
            "PCIe transaction drain failed",
            "PCIe-transaktionerna kunde inte tömmas",
        ),
        Msg::DmaOrphanQuiescence => (
            "device quiescence not verified",
            "enhetens stopp kunde inte verifieras",
        ),
        Msg::DmaOrphanReset => (
            "DMA reset and invalidation not verified",
            "DMA-återställning och invalidering kunde inte verifieras",
        ),
        Msg::AcpiTables => ("ACPI tables:", "ACPI-tabeller:"),
        Msg::AcpiCpus => ("Processors:", "Processorer:"),
        Msg::AcpiNone => ("No ACPI found.", "Ingen ACPI hittad."),
        Msg::AcpiIoapic => ("I/O APIC at", "I/O APIC på"),
        Msg::PsName => ("NAME", "NAMN"),
        Msg::PsThreadCount => ("THREADS", "TRÅDAR"),
        Msg::PsMemory => ("MEMORY", "MINNE"),
        Msg::PsState => ("STATE", "LÄGE"),
        Msg::PsCpu => ("CPU (s)", "CPU (s)"),
        Msg::PsStack => ("STACK", "STACK"),
        Msg::PsProcesses => ("processes", "processer"),
        Msg::PsThreads => ("threads", "trådar"),
        Msg::PsSwitches => ("thread switches since start", "trådbyten sedan start"),
        Msg::CapNoProcess => ("No such process:", "Ingen sådan process:"),
        Msg::CapNone => ("(no capabilities)", "(inga capabilities)"),
        Msg::CapRevoked => ("revoked", "återkallad"),
        Msg::CapBudget => ("created, of", "skapade, av"),
        Msg::CapKind => ("KIND", "SORT"),
        Msg::CapObject => ("OBJECT", "OBJEKT"),
        Msg::CapRights => ("RIGHTS", "RÄTTIGHETER"),
        Msg::CapFlags => ("FLAGS", "FLAGGOR"),
        Msg::CapDepth => ("DEPTH", "DJUP"),
        Msg::CapOrigin => ("ORIGIN", "URSPRUNG"),
        Msg::CapKernel => ("kernel", "kärnan"),
        Msg::CapListNoMemory => ("Out of memory for the list", "Slut på minne för listan"),
        Msg::LogTotal => ("Events since start:", "Händelser sedan start:"),
        Msg::LogLines => (
            "lines (with \"all\" after the command: every line kept)",
            "rader (med \"all\" efter kommandot: alla sparade rader)",
        ),
        Msg::LogGone => (
            "lines are gone, there was no room",
            "rader är borta, de fick inte plats",
        ),
        Msg::ArgLines => ("lines", "rader"),
        Msg::HwLogOn => (
            "Hardware log on. Do what goes wrong, then: log hw",
            "Hårdvaruloggen är på. Gör det som går fel, och sedan: log hw",
        ),
        Msg::HwLogOff => ("Hardware log off", "Hårdvaruloggen är av"),
        Msg::HwLogEmpty => (
            "The hardware log is off and empty. Turn it on: log hw on",
            "Hårdvaruloggen är av och tom. Slå på den: log hw on",
        ),
        Msg::HwLogFailed => (
            "Could not switch the hardware log",
            "Kunde inte slå på eller av hårdvaruloggen",
        ),
        Msg::LogStart => (
            "This start is written to the USB stick, in the partition TOREN-LOGS. It takes about half a minute.",
            "Den här starten skrivs till USB-stickan, i partitionen TOREN-LOGS. Det tar ungefär en halv minut.",
        ),
        Msg::LogStarted => (
            "Do what goes wrong, and write 'log save'. 'shutdown' and 'reboot' save once more by themselves.",
            "Gör det som går fel och skriv 'log save'. 'shutdown' och 'reboot' sparar en gång till av sig själva.",
        ),
        Msg::LogSaveOpen => (
            "The file is not encrypted: anyone who has the stick can read it.",
            "Filen är inte krypterad: den som har stickan kan läsa den.",
        ),
        Msg::LogSaving => (
            "Saving. USB keyboards and mice stop until it is done...",
            "Sparar. USB-tangentbord och USB-möss står stilla tills det är klart...",
        ),
        Msg::LogSaved => ("Saved:", "Sparad:"),
        Msg::LogNotSaved => ("Not saved", "Inte sparad"),
        Msg::LogDropped => ("lost (log busy)", "förlorade (loggen upptagen)"),
        Msg::EvBootComplete => ("System started", "Systemet har startat"),
        Msg::EvCpuException => ("CPU exception", "CPU-undantag"),
        Msg::EvKernelPanic => ("Kernel panic", "Kärnpanik"),
        Msg::EvMemoryAllocationFailed => (
            "Memory allocation failed",
            "Minnesallokeringen misslyckades",
        ),
        Msg::EvSelftestFinished => ("Self-test finished", "Självtestet är klart"),
        Msg::EvWxAuditFailed => (
            "W^X audit found violations",
            "W^X-granskningen hittade överträdelser",
        ),
        Msg::EvSettingChanged => ("Setting changed", "Inställningen ändrades"),
        Msg::EvMemoryReclaimed => (
            "Bootloader memory reclaimed",
            "Bootladdarens minne återtaget",
        ),
        Msg::EvSmpStarted => ("Processor cores started", "Processorkärnor startade"),
        Msg::EvUserFault => (
            "A program was stopped after a CPU exception",
            "Ett program stoppades efter ett processorundantag",
        ),
        Msg::EvMemoryRevoked => (
            "Shared memory was revoked: a mapping was zeroed or removed",
            "Delat minne återkallades: en mappning nollades eller togs bort",
        ),
        Msg::EvProgramPanicked => (
            "A program stopped itself because of a bug",
            "Ett program stoppade sig självt på grund av ett fel i koden",
        ),
        Msg::EvWallpaperUnavailable => (
            "The desktop wallpaper could not be loaded; using a solid color",
            "Skrivbordets bakgrundsbild kunde inte läsas in; använder enfärgad bakgrund",
        ),
    };
    match lang {
        Lang::En => en,
        Lang::Sv => sv,
    }
}

/// Text without colour codes, in memory with a fixed size.
pub struct Plain<'a> {
    room: &'a mut [u8],
    len: usize,
    in_code: bool,
    full: bool,
}

impl<'a> Plain<'a> {
    const CUT: &'static [u8] = b"\n(cut: no more room)\n";

    pub fn new(room: &'a mut [u8]) -> Self {
        Plain {
            room,
            len: 0,
            in_code: false,
            full: false,
        }
    }

    pub fn add(&mut self, text: &[u8]) {
        for &byte in text {
            if self.in_code {
                // ESC [ digits and semicolons, then a letter.
                self.in_code = !byte.is_ascii_alphabetic();
            } else if byte == 0x1b {
                self.in_code = true;
            } else if self.len + Self::CUT.len() < self.room.len() {
                self.room[self.len] = byte;
                self.len += 1;
            } else {
                self.full = true;
            }
        }
    }

    /// How many bytes there are, with a last line that says so if some did not fit.
    pub fn finish(self) -> usize {
        if !self.full {
            return self.len;
        }
        let end = self.len + Self::CUT.len();
        self.room[self.len..end].copy_from_slice(Self::CUT);
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_has_no_colour_codes_and_says_when_it_is_cut() {
        let mut room = [0u8; 64];
        let mut plain = Plain::new(&mut room);
        plain.add(b"\x1b[31mred\x1b[");
        plain.add(b"0m, plain");
        let len = plain.finish();
        assert_eq!(&room[..len], b"red, plain");
        let mut plain = Plain::new(&mut room);
        plain.add(&[b'x'; 100]);
        let len = plain.finish();
        assert!(len <= 64 && room[..len].ends_with(b"x\n(cut: no more room)\n"));
    }

    #[test]
    fn codes_round_trip() {
        for &l in Lang::ALL {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
        assert_eq!(Lang::from_code("SV"), Some(Lang::Sv));
        assert_eq!(Lang::from_code("de"), None);
    }

    #[test]
    fn swedish_differs_where_it_should() {
        assert_eq!(t(Lang::Sv, Msg::HelpHelp), "Visar den här listan");
        assert_eq!(t(Lang::En, Msg::HelpHelp), "Show this list");
    }
}

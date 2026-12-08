//! Språkstöd (i18n).
//!
//! Regler:
//! - Ingen text som användaren ser får hårdkodas i koden. Använd `t(Msg::...)`.
//! - Engelska är källspråk och reservspråk. Andra språk är översättningar.
//! - Kommandonamn, flaggor och filnamn översätts ALDRIG (skript ska fungera
//!   oavsett språk). Bara meddelanden och hjälptexter översätts.
//! - Makrot nedan kräver att varje meddelande har text för varje språk, så
//!   kompilatorn stoppar bygget om en översättning saknas.
//!
//! Nytt språk: lägg till en variant i `Lang`, ett fält i makrot och en text per
//! meddelande. Kompilatorn visar exakt vilka som saknas.
//!
//! Senare, när kärnan har en heap: byt till Fluent (projectfluent.org), som
//! klarar plural och grammatik som skiljer mellan språk.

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

    /// Språkets namn på språket självt (så man hittar sitt språk även om
    /// gränssnittet råkar stå på ett språk man inte förstår).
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

/// Slå upp ett meddelande på det aktuella språket.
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
    Motd { en: "Impossible is just a word that hasn't got a kernel yet.", sv: "Omöjligt är bara ett ord som ännu inte har fått en kärna." }
    TypeHelp { en: "Type 'help' for commands.", sv: "Skriv 'help' för kommandon." }
    BaseRevUnsupported { en: "The bootloader does not support Limine protocol base revision 3", sv: "Bootladdaren stöder inte Limine-protokollets basrevision 3" }

    // ---- Skalet ----
    HelpTitle { en: "Commands", sv: "Kommandon" }
    HelpAliases { en: "(DOS and Linux names both work)", sv: "(DOS- och Linux-namn fungerar båda)" }
    HelpFooter { en: "Tab completes, Up/Down browse history, Ctrl+C cancels the line.", sv: "Tab kompletterar, pil upp/ned bläddrar i historiken, Ctrl+C avbryter raden." }
    UnknownCommand { en: "Unknown command:", sv: "Okänt kommando:" }
    TryHelp { en: "(type 'help')", sv: "(skriv 'help')" }
    Usage { en: "Usage:", sv: "Användning:" }
    ArgFile { en: "<file>", sv: "<fil>" }
    ArgText { en: "<text>", sv: "<text>" }

    // ---- Hjälptexter ----
    HelpHelp { en: "Show this list", sv: "Visar den här listan" }
    HelpClear { en: "Clear the screen (also Ctrl+L)", sv: "Rensar skärmen (även Ctrl+L)" }
    HelpEcho { en: "Print text", sv: "Skriver ut text" }
    HelpLs { en: "List files", sv: "Listar filer" }
    HelpCat { en: "Show the contents of a file", sv: "Visar innehållet i en fil" }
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
    HelpCrash { en: "Trigger a CPU exception (tests the error screen)", sv: "Utlöser ett CPU-undantag (test av felskärmen)" }

    // ---- Filer ----
    NoSuchFile { en: "No such file:", sv: "Filen finns inte:" }
    FilesWord { en: "file(s)", sv: "fil(er)" }
    BytesWord { en: "bytes", sv: "byte" }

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
    MemKernelModules { en: "kernel and modules", sv: "kärna och moduler" }
    MemFramebuffer { en: "framebuffer", sv: "bildbuffert" }
    MemUnknown { en: "unknown", sv: "okänt" }

    // ---- cpu, date, whoami ----
    Architecture { en: "Architecture:", sv: "Arkitektur:" }
    Processor { en: "Processor:", sv: "Processor:" }
    NoRtc { en: "No real-time clock on this platform yet.", sv: "Ingen realtidsklocka på den här plattformen ännu." }
    WhoamiNote { en: "(there are no other users yet. You own everything here, as it should be.)", sv: "(det finns inga andra användare än. Du äger allt här, precis som det ska vara.)" }

    // ---- Språk och tangentbord ----
    Language { en: "Language:", sv: "Språk:" }
    Keyboard { en: "Keyboard:", sv: "Tangentbord:" }
    TimeZone { en: "Time zone:", sv: "Tidszon:" }
    TimeZoneUtc { en: "UTC (time zones are not supported yet)", sv: "UTC (tidszoner stöds inte än)" }
    Available { en: "Available:", sv: "Tillgängliga:" }
    UnknownLanguage { en: "Unknown language:", sv: "Okänt språk:" }
    UnknownKeymap { en: "Unknown keyboard layout:", sv: "Okänd tangentbordslayout:" }
    KeymapSe { en: "Swedish", sv: "svenskt" }
    KeymapUs { en: "US English", sv: "amerikanskt" }

    // ---- Avstängning m.m. ----
    Rebooting { en: "Restarting...", sv: "Startar om..." }
    ShuttingDown { en: "Shutting down. Bye!", sv: "Stänger av. Hej då!" }
    CrashWarn { en: "You asked for it...", sv: "Du bad om det..." }

    // ---- Fel ----
    KernelPanic { en: "*** KERNEL PANIC ***", sv: "*** KÄRNPANIK ***" }
    CpuException { en: "*** CPU EXCEPTION", sv: "*** CPU-UNDANTAG" }
    ErrorCode { en: "error code", sv: "felkod" }
    PageFaultAddr { en: "Address that caused the page fault (CR2):", sv: "Adress som orsakade sidfelet (CR2):" }
    Halted { en: "The system has been halted. Restart the machine.", sv: "Systemet har stoppats. Starta om maskinen." }
}

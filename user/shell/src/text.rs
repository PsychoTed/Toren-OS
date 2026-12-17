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
    HelpCat,
    HelpWrite,
    HelpMkdir,
    HelpRm,
    HelpLsblk,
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
    Language,
    UnknownLanguage,
    Available,
    Rebooting,
    ShuttingDown,
    Uptime,
    FsUnavailable,
    NotYet,
    ProgramEnded,
    Cancelled,
    NoPower,
}

/// The text of `msg` in `lang`.
pub fn t(lang: Lang, msg: Msg) -> &'static str {
    let (en, sv) = match msg {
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
        Msg::HelpVer => ("Show system version", "Visar systemversion"),
        Msg::HelpTime => ("Show the time (RTC)", "Visar tiden (RTC)"),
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
        Msg::NotYet => (
            "is not in the user shell yet (boot without shell=user for the kernel shell)",
            "finns inte i skalet i användarläge än (starta utan shell=user för kärnans skal)",
        ),
        Msg::ProgramEnded => ("The program ended:", "Programmet avslutades:"),
        Msg::Cancelled => ("Cancelled.", "Avbrutet."),
        Msg::NoPower => (
            "No right to power off or restart.",
            "Ingen rätt att stänga av eller starta om.",
        ),
    };
    match lang {
        Lang::En => en,
        Lang::Sv => sv,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

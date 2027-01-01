// SPDX-License-Identifier: MIT OR Apache-2.0
//! The words of the boot picture. The letters that are in this file are the ones that the picture can show (build.rs).

/// What the computer does while the bar stands at a step. The numbers are the kernel's (`kernel/src/boot_picture.rs`).
pub const STEPS: usize = 6;

pub struct Texts {
    pub steps: [&'static str; STEPS],
    pub show_text: &'static str,
    pub password: &'static str,
    pub words: &'static str,
    pub keyboard: &'static str,
    pub to_words: &'static str,
    pub to_password: &'static str,
    pub skip: &'static str,
    pub checking: &'static str,
    pub wrong: &'static str,
    pub not_a_key: &'static str,
    /// `{}` is the number of words.
    pub count: &'static str,
    /// `{}` is the word's place.
    pub unknown: &'static str,
    pub little_memory: &'static str,
    pub failed: &'static str,
}

/// The texts for the boot line's or the disk's `lang`. English for one that is not here.
pub fn of(language: &str) -> &'static Texts {
    match language {
        "sv" => &SWEDISH,
        "de" => &GERMAN,
        "fr" => &FRENCH,
        _ => &ENGLISH,
    }
}

#[cfg(test)]
pub const ALL: [&Texts; 4] = [&ENGLISH, &SWEDISH, &GERMAN, &FRENCH];

static ENGLISH: Texts = Texts {
    steps: [
        "Starting",
        "Starting keyboard and mouse",
        "Opening the disk",
        "Starting the network",
        "Starting sound and graphics",
        "Starting the desktop",
    ],
    show_text: "Esc: show what happens as text",
    password: "The disk is locked. Type its password:",
    words: "Type the 24 words of the recovery key:",
    keyboard: "Keyboard layout",
    to_words: "Enter: unlock     Tab: use the recovery key",
    to_password: "Enter: unlock     Tab: use the password",
    skip: "Ctrl+C: start without your files",
    checking: "Checking …",
    wrong: "Wrong password or recovery key. Try again.",
    not_a_key: "These words are not a recovery key: one is wrong, or two are swapped.",
    count: "That was {} words. The recovery key has 24.",
    unknown: "Word {} is not in the word list.",
    little_memory: "Too little free memory to check a password. Press Tab and use the recovery key.",
    failed: "The disk could not be unlocked. Press Esc to read why.",
};

static SWEDISH: Texts = Texts {
    steps: [
        "Startar",
        "Startar tangentbord och mus",
        "Öppnar disken",
        "Startar nätverket",
        "Startar ljud och grafik",
        "Startar skrivbordet",
    ],
    show_text: "Esc: visa vad som händer som text",
    password: "Disken är låst. Skriv dess lösenord:",
    words: "Skriv återställningsnyckelns 24 ord:",
    keyboard: "Tangentbordslayout",
    to_words: "Enter: lås upp     Tab: använd återställningsnyckeln",
    to_password: "Enter: lås upp     Tab: använd lösenordet",
    skip: "Ctrl+C: starta utan dina filer",
    checking: "Kontrollerar …",
    wrong: "Fel lösenord eller återställningsnyckel. Försök igen.",
    not_a_key: "Orden är ingen återställningsnyckel: ett är fel, eller två har bytt plats.",
    count: "Det var {} ord. Återställningsnyckeln har 24.",
    unknown: "Ord {} finns inte i ordlistan.",
    little_memory: "För lite ledigt minne för att pröva ett lösenord. Tryck Tab och använd återställningsnyckeln.",
    failed: "Disken kunde inte låsas upp. Tryck Esc för att läsa varför.",
};

static GERMAN: Texts = Texts {
    steps: [
        "Wird gestartet",
        "Tastatur und Maus werden gestartet",
        "Der Datenträger wird geöffnet",
        "Das Netzwerk wird gestartet",
        "Ton und Grafik werden gestartet",
        "Der Desktop wird gestartet",
    ],
    show_text: "Esc: als Text zeigen, was geschieht",
    password: "Der Datenträger ist gesperrt. Passwort eingeben:",
    words: "Die 24 Wörter des Wiederherstellungsschlüssels eingeben:",
    keyboard: "Tastaturbelegung",
    to_words: "Enter: entsperren     Tab: Wiederherstellungsschlüssel verwenden",
    to_password: "Enter: entsperren     Tab: Passwort verwenden",
    skip: "Strg+C: ohne eigene Dateien starten",
    checking: "Wird geprüft …",
    wrong: "Falsches Passwort oder falscher Wiederherstellungsschlüssel.",
    not_a_key: "Das ist kein Wiederherstellungsschlüssel: ein Wort ist falsch oder zwei sind vertauscht.",
    count: "Das waren {} Wörter. Der Wiederherstellungsschlüssel hat 24.",
    unknown: "Wort {} steht nicht in der Wortliste.",
    little_memory: "Zu wenig freier Speicher für ein Passwort. Tab: Wiederherstellungsschlüssel.",
    failed: "Der Datenträger ließ sich nicht entsperren. Esc zeigt den Grund.",
};

static FRENCH: Texts = Texts {
    steps: [
        "Démarrage",
        "Démarrage du clavier et de la souris",
        "Ouverture du disque",
        "Démarrage du réseau",
        "Démarrage du son et de l’affichage",
        "Démarrage du bureau",
    ],
    show_text: "Échap : afficher le déroulement en texte",
    password: "Le disque est verrouillé. Saisissez son mot de passe :",
    words: "Saisissez les 24 mots de la clé de récupération :",
    keyboard: "Disposition du clavier",
    to_words: "Entrée : déverrouiller     Tab : utiliser la clé de récupération",
    to_password: "Entrée : déverrouiller     Tab : utiliser le mot de passe",
    skip: "Ctrl+C : démarrer sans vos fichiers",
    checking: "Vérification …",
    wrong: "Mot de passe ou clé de récupération incorrects. Réessayez.",
    not_a_key: "Ce n’est pas une clé de récupération : un mot est faux, ou deux sont inversés.",
    count: "Vous avez saisi {} mots. La clé de récupération en a 24.",
    unknown: "Le mot {} n’est pas dans la liste.",
    little_memory: "Trop peu de mémoire libre pour un mot de passe. Tab : clé de récupération.",
    failed: "Le disque n’a pas pu être déverrouillé. Échap affiche la raison.",
};

// SPDX-License-Identifier: MIT OR Apache-2.0
//! Update files for Toren OS: the person who releases Toren makes a key and signs with it here, on
//! a computer without a network (README.md). The format and the signatures are `toren_update`'s.

mod key;

#[path = "../../../user/boot-slots.rs"]
#[allow(dead_code)] // shared with the installer
mod boot_slots;
#[path = "../../../user/installer/src/image.rs"]
#[allow(dead_code)] // shared with the installer
mod image;

extern crate alloc;

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

use sha2::{Digest, Sha384};
use tfs::words;
use toren_update::notice::{self, Notice, NoticeKey};
use toren_update::{
    Files, HEAD, Manifest, NoticeSecret, PublicKey, SECURITY_VERSION, SecretKey, System, Version,
};
use zeroize::Zeroizing;

const USAGE: &str = "\
sign-update: make, sign and check update files for Toren OS.
Files that exist are never overwritten.

Usage: sign-update [--secret-stdin] COMMAND

  new-key KEY PUB          make a new key: KEY is private and encrypted with a passphrase, PUB is
                           public and goes into Toren's source code (user/updater/keys)
  restore-key KEY PUB      make the same two files again from the 24 words on paper
  sign KEY FILE OUT        sign FILE (from `make update-file`) and write the update file OUT
  check PUB FILE           say what is in the update file FILE, if it is signed with PUB's key
  new-notice-key SECRET PUB
                           make the weaker key that only says which version is the latest. SECRET is one
                           line of text for the secret TOREN_NOTICE_KEY on GitHub, PUB is public
  check-notice-key PUB...  say whether the secret TOREN_NOTICE_KEY belongs to one of the public notice keys PUB
  sign-notice PUB OUT FILE...
                           what GitHub does every day: name the newest of the update files FILE that is
                           signed with the main key PUB, and write a notice of it, dated now, and its head to OUT
  check-notice PUB FILE    say what is in the notice FILE, if it is signed with the notice key PUB
  pack IMAGE OUT VERSION COMMIT TIME
                           what `make update-file` does: put a system image in a file to sign

  --secret-stdin           for tests: read the passphrase, and for restore-key then the words, as
                           lines from standard input, and ask nothing

Exit status: 0 done, 1 error, 2 wrong usage.";

const PASSPHRASE_CHARS: usize = 12;
/// The slot's last MiB belongs to the head of the update file (docs/INSTALLER.md).
const SPARE_BLOCKS: u64 = (1 << 20) / image::BLOCK as u64;

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let ask = Ask {
        script: args.first().is_some_and(|a| a == "--secret-stdin"),
    };
    if ask.script {
        args.remove(0);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["new-key", key, public] => new_key(&ask, key, public),
        ["restore-key", key, public] => restore_key(&ask, key, public),
        ["sign", key, file, out] => sign(&ask, key, file, out),
        ["check", public, file] => check(public, file),
        ["new-notice-key", file, public] => new_notice_key(file, public),
        ["sign-notice", public, out, ref files @ ..] if !files.is_empty() => {
            sign_notice(public, out, files)
        }
        ["check-notice-key", ref publics @ ..] if !publics.is_empty() => check_notice_key(publics),
        ["check-notice", public, file] => check_notice(public, file),
        ["pack", image, out, version, commit, time] => pack(image, out, version, commit, time),
        ["-h" | "--help"] => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sign-update: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The person at the keyboard, or a test's lines.
struct Ask {
    script: bool,
}

impl Ask {
    fn line(&self) -> Result<Zeroizing<String>> {
        let mut line = Zeroizing::new(String::new());
        let read = io::stdin().lock().read_line(&mut line);
        match read {
            Ok(1..) => Ok(Zeroizing::new(line.trim().to_owned())),
            Ok(0) => Err("nothing was typed".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn hidden(&self, question: &str) -> Result<Zeroizing<String>> {
        if self.script {
            return self.line();
        }
        rpassword::prompt_password(question)
            .map(Zeroizing::new)
            .map_err(|e| e.to_string())
    }

    fn new_passphrase(&self) -> Result<Zeroizing<String>> {
        if self.script {
            return self.line();
        }
        println!("Choose a passphrase of at least {PASSPHRASE_CHARS} characters for the key file.");
        loop {
            let first = self.hidden("Passphrase: ")?;
            if first.chars().count() < PASSPHRASE_CHARS {
                println!("Too short.");
            } else if *self.hidden("The same again: ")? != *first {
                println!("They differ.");
            } else {
                return Ok(first);
            }
        }
    }

    /// Show the words, and ask for some of them back.
    fn write_down(&self, secret: &key::Secret) -> Result<()> {
        let all = words::recovery_words(secret);
        println!("The key as 24 words:\n");
        for (row, chunk) in all.chunks(4).enumerate() {
            let line: Vec<String> = chunk
                .iter()
                .enumerate()
                .map(|(i, word)| format!("{:2} {word:<8}", row * 4 + i + 1))
                .collect();
            println!("    {}", line.join("  "));
        }
        println!(
            "\nWrite them on paper and keep it in a safe place. They are the whole key: whoever has \
             them can sign\nupdates, and without them and without the key file nobody can.\n"
        );
        if self.script {
            return Ok(());
        }
        // One word from each third of the list.
        for (third, random) in key::random::<3>()?.iter().enumerate() {
            let number = third * 8 + usize::from(random % 8);
            loop {
                print!("Type word {} from the paper: ", number + 1);
                io::stdout().flush().map_err(|e| e.to_string())?;
                if self.line()?.eq_ignore_ascii_case(all[number]) {
                    break;
                }
                println!("That is not word {}.", number + 1);
            }
        }
        Ok(())
    }
}

fn read(path: &str) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

/// A new file, and a private one only for its owner.
fn write(path: &str, private: bool, parts: &[&[u8]]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options.open(path).map_err(|e| format!("{path}: {e}"))?;
    parts
        .iter()
        .try_for_each(|part| file.write_all(part))
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{path}: {e}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn fingerprint(public: &[u8]) -> Result<String> {
    let key = PublicKey::parse(public).ok_or("this is not a public key of sign-update")?;
    Ok(hex(&key.fingerprint()))
}

fn new_key(ask: &Ask, key: &str, public: &str) -> Result<()> {
    nothing_there(&[key, public])?;
    let secret = key::random()?;
    ask.write_down(&secret)?;
    save_key(ask, &secret, key, public)
}

fn restore_key(ask: &Ask, key: &str, public: &str) -> Result<()> {
    nothing_there(&[key, public])?;
    let passphrase = if ask.script { Some(ask.line()?) } else { None };
    if !ask.script {
        println!("Type the 24 words from the paper on one line, with spaces between them:");
    }
    let secret = words::parse_recovery_words(&ask.line()?)
        .map(key::Secret::new)
        .map_err(|e| format!("the words are not right: {e:?}"))?;
    match passphrase {
        Some(passphrase) => save_key_with(&secret, &passphrase, key, public),
        None => save_key(ask, &secret, key, public),
    }
}

/// Before anybody writes down 24 words in vain.
fn nothing_there(paths: &[&str]) -> Result<()> {
    match paths.iter().find(|path| Path::new(path).exists()) {
        Some(path) => Err(format!("{path} exists already, and is left as it is")),
        None => Ok(()),
    }
}

fn save_key(ask: &Ask, secret: &key::Secret, key: &str, public: &str) -> Result<()> {
    save_key_with(secret, &ask.new_passphrase()?, key, public)
}

fn save_key_with(secret: &key::Secret, passphrase: &str, key: &str, public: &str) -> Result<()> {
    let sealed = key::seal(secret, passphrase.as_bytes(), key::Cost::FULL)?;
    let bytes = SecretKey::from_secret(secret).public();
    write(key, true, &[&sealed])?;
    write(public, false, &[&bytes])?;
    println!("{key}: the private key. Keep it on the USB stick, and nowhere else.");
    println!("{public}: the public key {}", fingerprint(&bytes)?);
    Ok(())
}

/// The image in an update file, and its manifest: the image is the one the manifest names.
fn contents(file: &[u8]) -> Result<(Manifest, &[u8])> {
    let manifest = Manifest::unproven(file).map_err(|e| e.text())?;
    let bytes = file.get(HEAD..).ok_or("the file is cut off")?;
    manifest.check_image(bytes).map_err(|e| e.text())?;
    let image = image::Image::parse(bytes)?;
    if image.blocks + SPARE_BLOCKS != manifest.slot_blocks {
        return Err("the image does not have the size that the file says".into());
    }
    Ok((manifest, bytes))
}

fn show(manifest: &Manifest) {
    println!("{}", manifest.system);
    println!("  security version {}", manifest.system.security);
    println!("  image of {} bytes, SHA-384:", manifest.image_bytes);
    for half in manifest.image_sha384.chunks(24) {
        println!("    {}", hex(half));
    }
}

fn sign(ask: &Ask, key: &str, file: &str, out: &str) -> Result<()> {
    nothing_there(&[out])?;
    let sealed = read(key)?;
    let bytes = read(file)?;
    let (manifest, image) = contents(&bytes)?;
    show(&manifest);
    let secret = loop {
        let passphrase = ask.hidden("Passphrase of the key, to sign this: ")?;
        match key::open(&sealed, passphrase.as_bytes())? {
            Some(secret) => break secret,
            None if ask.script => return Err("wrong passphrase".into()),
            None => println!("Wrong passphrase, or a damaged key file."),
        }
    };
    println!("Signing. It takes some seconds.");
    let key = SecretKey::from_secret(&secret);
    let head = key.sign(&manifest);
    // Whoever gets the file can check it. A computer that made an error must not give it out.
    let public = key.public();
    let trusted = PublicKey::parse(&public).ok_or("the key does not work")?;
    if toren_update::open(&head, &[trusted]) != Ok(manifest) {
        return Err("the signatures are wrong: nothing was written".into());
    }
    write(out, false, &[&head, image])?;
    println!("{out}: signed with the key {}", fingerprint(&public)?);
    Ok(())
}

fn check(public: &str, file: &str) -> Result<()> {
    let public = read(public)?;
    let key = PublicKey::parse(&public).ok_or("this is not a public key of sign-update")?;
    let bytes = read(file)?;
    toren_update::open(&bytes, &[key]).map_err(|e| e.text())?;
    show(&contents(&bytes)?.0);
    println!(
        "Signed with the key {}, and not changed.",
        fingerprint(&public)?
    );
    Ok(())
}

/// The secret is in the environment, and never among the arguments, which other programs can see.
const NOTICE_SECRET: &str = "TOREN_NOTICE_KEY";

fn now() -> Result<u64> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    Ok(now.map_err(|_| "the clock is wrong")?.as_secs())
}

/// No passphrase and no paper: it is easily replaced, and a thief of it can install nothing.
fn new_notice_key(file: &str, public: &str) -> Result<()> {
    nothing_there(&[file, public])?;
    let secret: key::Secret = key::random()?;
    let line = Zeroizing::new(hex(&secret[..]) + "\n");
    let bytes = NoticeSecret::from_secret(&secret).public();
    write(file, true, &[line.as_bytes()])?;
    write(public, false, &[&bytes])?;
    println!(
        "{file}: put its line in the secret {NOTICE_SECRET} on GitHub, and then delete the file."
    );
    println!("{public}: the public key {}", notice_fingerprint(&bytes)?);
    Ok(())
}

fn notice_fingerprint(public: &[u8]) -> Result<String> {
    let key = NoticeKey::parse(public).ok_or("this is not a public notice key")?;
    Ok(hex(&key.fingerprint()))
}

fn notice_secret(line: &str) -> Option<key::Secret> {
    let line = line.trim().as_bytes();
    if line.len() != 64 || !line.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut secret = key::Secret::default();
    for (byte, digits) in secret.iter_mut().zip(line.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    }
    Some(secret)
}

fn secret_of_github() -> Result<key::Secret> {
    let secret = std::env::var(NOTICE_SECRET).map(Zeroizing::new);
    let secret = secret.ok().and_then(|line| notice_secret(&line));
    secret.ok_or_else(|| format!("{NOTICE_SECRET} does not hold a notice key"))
}

/// Before a version that trusts the key is released: with another key it would never get an answer.
fn check_notice_key(publics: &[&str]) -> Result<()> {
    let secret = secret_of_github()?;
    let own = NoticeSecret::from_secret(&secret).public();
    let fingerprint = notice_fingerprint(&own)?;
    for public in publics {
        if read(public)?[..] == own[..] {
            println!("{public}: {NOTICE_SECRET} is the other half of this key, {fingerprint}");
            return Ok(());
        }
    }
    Err(format!(
        "{NOTICE_SECRET} is the other half of {fingerprint}, and none of the files has that key"
    ))
}

fn sign_notice(public: &str, out: &str, files: &[&str]) -> Result<()> {
    nothing_there(&[out])?;
    let secret = secret_of_github()?;
    let (notice, head) = newest(public, files, now()?)?;
    let key = NoticeSecret::from_secret(&secret);
    let bytes = key.sign(&notice);
    let public = key.public();
    let trusted = NoticeKey::parse(&public).ok_or("the key does not work")?;
    if Notice::open(&bytes, &[trusted], notice.signed, notice.signed) != Ok(notice) {
        return Err("the signatures are wrong: nothing was written".into());
    }
    write(out, false, &[&bytes, &head])?;
    println!(
        "{out}: the latest is {}, signed with the key {}",
        notice.version,
        notice_fingerprint(&public)?
    );
    Ok(())
}

/// The newest of `files` that the main key signed. Only their heads are looked at, so a file may be cut after
/// that: nothing is installed from here.
fn newest(public: &str, files: &[&str], signed: u64) -> Result<(Notice, Vec<u8>)> {
    let public = read(public)?;
    let key = PublicKey::parse(&public).ok_or("this is not a public key of sign-update")?;
    let mut newest: Option<(Notice, Vec<u8>)> = None;
    for path in files {
        let mut bytes = read(path)?;
        let manifest = match toren_update::open(&bytes, &[key]) {
            Ok(manifest) => manifest,
            Err(why) => {
                println!("{path}: left out, {}", why.text());
                continue;
            }
        };
        println!("{path}: {}", manifest.system);
        let notice = Notice {
            version: manifest.system.version,
            made: manifest.system.made,
            head_sha384: Sha384::digest(&bytes[..HEAD]).into(),
            signed,
        };
        if newest
            .as_ref()
            .is_none_or(|(n, _)| (n.version, n.made) < (notice.version, notice.made))
        {
            bytes.truncate(HEAD);
            newest = Some((notice, bytes));
        }
    }
    newest.ok_or_else(|| "none of the files is an update signed with that key".into())
}

fn check_notice(public: &str, file: &str) -> Result<()> {
    let public = read(public)?;
    let key = NoticeKey::parse(&public).ok_or("this is not a public notice key")?;
    let bytes = read(file)?;
    if bytes.len() != notice::FILE {
        return Err(format!(
            "{file} does not have the size of a notice and a head"
        ));
    }
    let notice = Notice::open(bytes.get(..HEAD).unwrap_or_default(), &[key], 0, now()?)
        .map_err(|why| format!("{file} is not to be used: {why:?}"))?;
    let hours = now()?.saturating_sub(notice.signed) / 3600;
    println!(
        "The latest version is {}. Signed {hours} hours ago, with the key {}.",
        notice.version,
        notice_fingerprint(&public)?
    );
    Ok(())
}

fn pack(image: &str, out: &str, version: &str, commit: &str, time: &str) -> Result<()> {
    let bytes = read(image)?;
    let blocks = image::Image::parse(&bytes)?.blocks;
    let manifest = Manifest {
        system: System {
            version: Version::parse(version).ok_or("VERSION is three numbers with dots")?,
            security: SECURITY_VERSION,
            made: time.parse().map_err(|_| "TIME is seconds since 1970")?,
            commit: toren_update::commit(commit)
                .ok_or("COMMIT is at most 16 letters and digits")?,
            files: Files {
                major: tfs::format::FORMAT_MAJOR,
                minor: tfs::format::FORMAT_MINOR,
                ro_compat: tfs::format::KNOWN_RO_COMPAT,
                incompat: tfs::format::KNOWN_INCOMPAT,
            },
        },
        image_bytes: bytes.len() as u64,
        image_sha384: Sha384::digest(&bytes).into(),
        slot_blocks: blocks + SPARE_BLOCKS,
    };
    let mut head = vec![0; HEAD];
    head[..toren_update::MANIFEST].copy_from_slice(&manifest.to_bytes());
    // Made again by each build, unlike everything else here.
    let written = File::create(out).and_then(|mut file| {
        file.write_all(&head)?;
        file.write_all(&bytes)
    });
    written.map_err(|e| format!("{out}: {e}"))?;
    println!("{out}: {}, not signed", manifest.system);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(version: [u32; 3]) -> Manifest {
        Manifest {
            system: System {
                version: Version(version),
                security: 1,
                made: 5,
                commit: [0; 16],
                files: Files {
                    major: 0,
                    minor: 0,
                    ro_compat: 0,
                    incompat: 0,
                },
            },
            image_bytes: 0,
            image_sha384: [0; 48],
            slot_blocks: 0,
        }
    }

    #[test]
    fn a_notice_names_the_newest_file_that_the_main_key_signed() {
        let folder = std::env::temp_dir().join(format!("sign-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
        let (main, other) = (
            SecretKey::from_secret(&[1; 32]),
            SecretKey::from_secret(&[2; 32]),
        );
        std::fs::write(path("pub"), main.public()).unwrap();
        for (name, key, version) in [
            ("old", &main, [0, 9, 9]),
            ("new", &main, [0, 10, 0]),
            ("forged", &other, [9, 0, 0]),
        ] {
            std::fs::write(path(name), key.sign(&system(version))).unwrap();
        }
        let files = [path("forged"), path("new"), path("old")];
        let files = files.each_ref().map(String::as_str);
        let (notice, head) = newest(&path("pub"), &files, 77).unwrap();
        assert_eq!((notice.version, notice.signed), (Version([0, 10, 0]), 77));
        assert_eq!(notice.head_sha384[..], Sha384::digest(&head)[..]);
        assert!(newest(&path("pub"), &files[..1], 77).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_secret_is_one_line_of_hexadecimal() {
        let secret: key::Secret = key::random().unwrap();
        let line = hex(&secret[..]);
        assert_eq!(notice_secret(&format!("{line}\n")).unwrap()[..], secret[..]);
        assert!(notice_secret(&line[1..]).is_none());
        assert!(notice_secret(&line.replacen(&line[..1], "+", 1)).is_none());
    }
}

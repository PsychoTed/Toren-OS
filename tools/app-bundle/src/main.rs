// SPDX-License-Identifier: MIT OR Apache-2.0
//! `app-bundle OUT ID...`: fetches apps from Flathub with everything that they need, into the file that the installer puts
//! them on the disk from (`user/app-bundle`). What is in it are Flathub's own files with Flathub's signature, unchanged.
//!
//! It installs the apps into nowhere ([`Nowhere`]) with the code that Toren installs with, and keeps what that asked for. So
//! all of it was checked, and nothing is missing.
//!
//! A file from the last day with the same apps is left alone, unless this program is newer: it may install more by then. From an
//! older one it takes what has not changed.

mod nowhere;

use app_bundle::{Bundle, NOT_FOUND, header};
use nowhere::Nowhere;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use toren_flatpak::{Keys, path};
use toren_packages::{Error, Packages, Progress, Server};

const FLATHUB: &str = "https://dl.flathub.org/repo/";
const KEY: &[u8] = include_bytes!("../../../user/packages/flathub.gpg");
const FRESH: u64 = 24 * 60 * 60;
/// The kernel gives the installer no larger bundle (`LINUX_APPS_MAX` in kernel/src/fs.rs), and then no app at all.
const MOST: usize = 1 << 30;

type Files = BTreeMap<String, Vec<u8>>;

/// Fetches with `fetch` what `old` does not have, and keeps everything.
struct Recorder<'a, F> {
    fetch: F,
    old: Option<&'a Bundle<'a>>,
    files: Files,
}

impl<F: FnMut(&str, u64) -> Result<Vec<u8>, Error>> Server for Recorder<'_, F> {
    fn get(
        &mut self,
        name: &str,
        most: u64,
        give: &mut dyn FnMut(&[u8]) -> toren_packages::Result<()>,
    ) -> toren_packages::Result<()> {
        // Everything else is named after its content, or after the commit that it is for.
        let can_change = [path::INDEX, path::INDEX_SIGNATURE].contains(&name);
        let mut data = Vec::new();
        let kept = self.old.filter(|_| !can_change).is_some_and(|mut old| {
            let all = old.get(name, most, &mut |piece| {
                data.extend_from_slice(piece);
                Ok(())
            });
            all.is_ok()
        });
        if !kept {
            data = (self.fetch)(name, most)?;
        }
        give(&data)?;
        self.files.insert(name.into(), data);
        Ok(())
    }
}

/// The bundle with the apps `ids`, as the server has them now.
fn make(
    fetch: impl FnMut(&str, u64) -> Result<Vec<u8>, Error>,
    keys: &Keys,
    ids: &[&str],
    old: Option<&Bundle<'_>>,
    now: u64,
) -> Result<Vec<u8>, Error> {
    let files = Files::new();
    let mut packages = Packages {
        server: Recorder { fetch, old, files },
        disk: Nowhere::default(),
        keys,
        now,
        spare: 0,
        // What is in the user's language comes from the app library: there is no room for all languages.
        language: "",
    };
    for id in ids {
        packages.install(id, &mut |progress| match progress {
            Progress::Begins { name, bytes } => {
                println!("app-bundle: {name}, {} MB", bytes.div_ceil(1_000_000));
            }
            Progress::EndOfLife { name, why } => println!("app-bundle: WARNING {name}: {why}"),
            Progress::Publisher { .. } | Progress::Done(_) => {}
        })?;
    }
    let files = packages.server.files;
    let sizes: Vec<_> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.len() as u64))
        .collect();
    let mut out = header(now, ids, &sizes).expect("a bundle's names and counts fit");
    for data in files.values() {
        out.extend_from_slice(data);
    }
    Ok(out)
}

fn fetch(name: &str, most: u64) -> Result<Vec<u8>, Error> {
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--retry", "3", "--max-filesize", &most.to_string()])
        .arg(format!("{FLATHUB}{name}"))
        .output()
        .map_err(|error| {
            eprintln!("app-bundle: curl does not start: {error}");
            Error::Server(0)
        })?;
    if !output.status.success() || output.stdout.len() as u64 > most {
        let why = String::from_utf8_lossy(&output.stderr);
        eprintln!("app-bundle: {name}, at most {most} bytes: {why}");
        return Err(Error::Server(NOT_FOUND));
    }
    Ok(output.stdout)
}

/// Whether a bundle made at `made` is left alone by a program that was built at `built`.
fn is_fresh(made: u64, now: u64, built: Option<u64>) -> bool {
    now.abs_diff(made) < FRESH && built.is_some_and(|built| built <= made)
}

fn run(out: &Path, ids: &[&str]) -> Result<(), String> {
    let seconds = |time: SystemTime| time.duration_since(UNIX_EPOCH).map(|time| time.as_secs());
    let now = seconds(SystemTime::now()).map_err(|_| "the clock is wrong")?;
    let built = std::env::current_exe().and_then(|own| own.metadata()?.modified());
    let built = built.ok().and_then(|time| seconds(time).ok());
    let old = std::fs::read(out).unwrap_or_default();
    let old = Bundle::parse(&old);
    let is_usable = old
        .as_ref()
        .is_some_and(|old| old.apps().eq(ids.iter().copied()));
    if is_usable
        && old
            .as_ref()
            .is_some_and(|old| is_fresh(old.made, now, built))
    {
        return Ok(());
    }
    println!(
        "Fetching the apps that come with Toren from Flathub: {}",
        ids.join(" ")
    );
    let keys = Keys::parse(KEY).map_err(|error| format!("Flathub's key: {error:?}"))?;
    let bytes = match make(fetch, &keys, ids, old.as_ref(), now) {
        Ok(bytes) => bytes,
        Err(Error::Server(_)) if is_usable => {
            println!("app-bundle: Flathub does not answer. The apps are those of the last time.");
            return Ok(());
        }
        Err(error) => {
            return Err(format!(
                "{error:?}. To build Toren without these apps: make LINUX_APPS="
            ));
        }
    };
    fits(bytes.len())?;
    let new = out.with_extension("new");
    let written = std::fs::File::create(&new)
        .and_then(|mut file| file.write_all(&bytes))
        .and_then(|()| std::fs::rename(&new, out));
    written.map_err(|error| format!("{}: {error}", out.display()))?;
    println!("app-bundle: {} MB", bytes.len().div_ceil(1_000_000));
    Ok(())
}

fn fits(bytes: usize) -> Result<(), String> {
    if bytes <= MOST {
        return Ok(());
    }
    Err(format!(
        "the apps are {} MB, and the installer takes at most {} MB. Choose fewer with LINUX_APPS",
        bytes.div_ceil(1_000_000),
        MOST / 1_000_000
    ))
}

/// Writes the build manifests of everything in `bundle` into the folder `out`. Flatpak's build program puts one into every app
/// and runtime: which source each part was built from.
fn manifests(bundle: &Path, out: &Path) -> Result<(), String> {
    let data = std::fs::read(bundle).map_err(|error| format!("{}: {error}", bundle.display()))?;
    let bundle = Bundle::parse(&data).ok_or("the bundle is not whole")?;
    let keys = Keys::parse(KEY).map_err(|error| format!("Flathub's key: {error:?}"))?;
    let mut packages = Packages {
        server: &bundle,
        disk: Nowhere::default(),
        keys: &keys,
        now: bundle.made,
        spare: 0,
        language: "",
    };
    for id in bundle.apps() {
        packages
            .install(id, &mut |_| {})
            .map_err(|error| format!("{id}: {error:?}"))?;
    }
    let mut found = packages.disk.named("manifest.json");
    // It says which release a runtime is.
    found.extend(packages.disk.named("os-release"));
    for (path, data) in found {
        let name = path.trim_start_matches('/').replace('/', "_");
        let data = data.ok_or_else(|| format!("{path} is too long"))?;
        std::fs::write(out.join(&name), data).map_err(|error| format!("{name}: {error}"))?;
        println!("{name}");
    }
    Ok(())
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments.as_slice() {
        ["--manifests", bundle, out] => manifests(Path::new(bundle), Path::new(out)),
        [out, ids @ ..] if !ids.is_empty() => run(Path::new(out), ids),
        _ => Err("app-bundle OUT ID..., or app-bundle --manifests BUNDLE FOLDER".into()),
    };
    if let Err(error) = result {
        eprintln!("app-bundle: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const HELLO: &str = "org.example.Hello";
    const NOW: u64 = 1_900_000_000;

    #[test]
    fn a_bundle_that_the_installer_would_not_get_is_refused() {
        assert_eq!(fits(MOST), Ok(()));
        assert!(fits(MOST + 1).unwrap_err().contains("LINUX_APPS"));
    }

    /// The repository that Flatpak's own tools made for `toren-flatpak`.
    fn fixture() -> PathBuf {
        [env!("CARGO_MANIFEST_DIR"), "../../user/toren-flatpak/tests"]
            .iter()
            .collect()
    }

    fn keys() -> Keys {
        Keys::parse(&std::fs::read(fixture().join("key.gpg")).unwrap()).unwrap()
    }

    #[test]
    fn a_bundle_from_an_older_program_is_made_again() {
        assert!(is_fresh(NOW, NOW + 60, Some(NOW)));
        assert!(!is_fresh(NOW, NOW + 60, Some(NOW + 30)));
        assert!(!is_fresh(NOW, NOW + 60, None));
        assert!(!is_fresh(NOW, NOW + FRESH, Some(NOW - 60)));
    }

    #[test]
    fn what_is_in_a_bundle_is_enough_to_install_from() {
        let mut fetched = Vec::new();
        let mut fetch = |name: &str, _: u64| {
            fetched.push(name.to_string());
            std::fs::read(fixture().join("repository").join(name)).map_err(|_| Error::Server(404))
        };
        let bytes = make(&mut fetch, &keys(), &[HELLO], None, NOW).unwrap();
        let bundle = Bundle::parse(&bytes).unwrap();
        assert_eq!(bundle.made, NOW);

        // As the installer does it.
        let keys = keys();
        let mut packages = Packages {
            server: &bundle,
            disk: Nowhere::default(),
            keys: &keys,
            now: bundle.made,
            spare: 0,
            language: "",
        };
        for id in bundle.apps() {
            assert_eq!(packages.install(id, &mut |_| {}), Ok(true));
        }
        let installed = packages.installed().unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].id, HELLO);
        assert!(!installed[0].runtime_version.is_empty());

        // The next one fetches only what can have changed.
        let first = std::mem::take(&mut fetched);
        assert!(first.len() > 2);
        let mut fetch = |name: &str, _: u64| {
            fetched.push(name.to_string());
            std::fs::read(fixture().join("repository").join(name)).map_err(|_| Error::Server(404))
        };
        let again = make(&mut fetch, &keys, &[HELLO], Some(&bundle), NOW).unwrap();
        assert!(again == bytes);
        assert_eq!(fetched, [path::INDEX, path::INDEX_SIGNATURE]);
    }
}

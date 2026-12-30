// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use std::sync::OnceLock;

const IMAGE: &[u8] = b"a system image";

fn manifest() -> Manifest {
    Manifest {
        system: running(),
        image_bytes: IMAGE.len() as u64,
        image_sha384: Sha384::digest(IMAGE).into(),
        slot_blocks: 28_160,
    }
}

fn running() -> System {
    System {
        version: Version([0, 5, 2]),
        security: 3,
        made: 1_798_071_518,
        commit: commit("0123456789ab").unwrap(),
        files: Files {
            major: 0,
            minor: 14,
            ro_compat: 1,
            incompat: 3,
        },
    }
}

/// A key pair, its public file and a signed head. Made once: signing is slow.
fn signed(secret: u8) -> (&'static [u8], &'static [u8]) {
    static MADE: [OnceLock<(Vec<u8>, Vec<u8>)>; 2] = [OnceLock::new(), OnceLock::new()];
    let (public, head) = MADE[usize::from(secret)].get_or_init(|| {
        let key = SecretKey::from_secret(&[secret; 32]);
        (key.public(), key.sign(&manifest()))
    });
    (public, head)
}

fn key(secret: u8) -> PublicKey<'static> {
    PublicKey::parse(signed(secret).0).unwrap()
}

#[test]
fn a_signed_file_opens_with_its_key_only() {
    let head = signed(0).1;
    assert_eq!(open(head, &[key(0)]), Ok(manifest()));
    // During a change of keys a system trusts two.
    assert_eq!(open(head, &[key(1), key(0)]), Ok(manifest()));
    assert_eq!(open(head, &[key(1)]), Err(Refused::Signature));
    assert_eq!(open(head, &[]), Err(Refused::NoKeys));
    assert_eq!(open(&head[..HEAD - 1], &[key(0)]), Err(Refused::Damaged));
    assert_eq!(open(b"PK", &[key(0)]), Err(Refused::NotAnUpdate));
    assert_ne!(key(0).fingerprint(), key(1).fingerprint());
}

#[test]
fn one_right_signature_is_not_enough() {
    let (good, other) = (signed(0).1, signed(1).1);
    for foreign in [MANIFEST..ML_AT, ML_AT..SIGNED_END] {
        let mut head = good.to_vec();
        head[foreign.clone()].copy_from_slice(&other[foreign.clone()]);
        assert_eq!(open(&head, &[key(0)]), Err(Refused::Signature));
        // Nor one from each of two trusted pairs.
        assert_eq!(open(&head, &[key(0), key(1)]), Err(Refused::Signature));
        head[foreign].fill(0);
        assert_eq!(open(&head, &[key(0)]), Err(Refused::Signature));
    }
}

#[test]
fn no_changed_byte_is_accepted() {
    let good = signed(0).1;
    let places = (0..MANIFEST)
        .step_by(37)
        .chain((MANIFEST..HEAD).step_by(1_201))
        .chain([ML_AT - 1, ML_AT, SIGNED_END - 1, SIGNED_END, HEAD - 1]);
    for at in places {
        let mut head = good.to_vec();
        head[at] ^= 1;
        assert!(open(&head, &[key(0)]).is_err(), "byte {at}");
    }
}

#[test]
fn a_manifest_reads_back_and_has_one_form() {
    let bytes = manifest().to_bytes();
    assert_eq!(Manifest::unproven(&bytes), Ok(manifest()));
    let changed = |at: usize| {
        let mut bytes = bytes;
        bytes[at] ^= 1;
        Manifest::unproven(&bytes)
    };
    assert_eq!(changed(3), Err(Refused::NotAnUpdate));
    assert_eq!(changed(20), Err(Refused::NotAnUpdate));
    assert_eq!(changed(35), Err(Refused::Architecture));
    // Bytes without a meaning yet.
    for at in [156, 176, MANIFEST - 1] {
        assert_eq!(changed(at), Err(Refused::Malformed), "byte {at}");
    }
}

#[test]
fn only_the_named_image_is_accepted() {
    assert_eq!(manifest().check_image(IMAGE), Ok(()));
    assert_eq!(
        manifest().check_image(b"a system imagf"),
        Err(Refused::Damaged)
    );
    assert_eq!(manifest().check_image(&IMAGE[1..]), Err(Refused::Damaged));
}

#[test]
fn only_a_system_that_may_follow_is_installed() {
    let after = |change: &dyn Fn(&mut System)| {
        let mut m = manifest();
        change(&mut m.system);
        m.may_follow(&running())
    };
    assert_eq!(after(&|_| ()), Ok(()));
    assert_eq!(
        after(&|s| s.version = Version([0, 5, 1])),
        Err(Refused::Older)
    );
    assert_eq!(after(&|s| s.made = 999), Err(Refused::Older));
    let newer = |s: &mut System| (s.version, s.made) = (Version([0, 10, 0]), 1);
    assert_eq!(after(&newer), Ok(()));
    assert_eq!(after(&|s| s.security = 4), Ok(()));
    assert_eq!(
        after(&|s| (s.version, s.security) = (Version([1, 0, 0]), 2)),
        Err(Refused::Security)
    );
    assert_eq!(after(&|s| s.files.incompat = 7), Ok(()));
    assert_eq!(after(&|s| s.files.incompat = 5), Err(Refused::Files));
    assert_eq!(after(&|s| s.files.ro_compat = 0), Err(Refused::Files));
    assert_eq!(after(&|s| s.files.minor = 15), Err(Refused::Files));
}

#[test]
fn versions_are_three_numbers() {
    assert_eq!(Version::parse("0.10.3"), Some(Version([0, 10, 3])));
    assert_eq!(Version([0, 10, 3]).to_string(), "0.10.3");
    for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.3-rc"] {
        assert_eq!(Version::parse(bad), None);
    }
}

/// Independent implementations of both standards accept what `sign` makes.
#[test]
fn others_accept_the_signatures() {
    use fips204::traits::{SerDes, Verifier};
    use fips205::traits::{SerDes as _, Verifier as _};
    let head: &[u8; HEAD] = signed(0).1.try_into().unwrap();
    let key = key(0);
    let ml = fips204::ml_dsa_87::PublicKey::try_from_bytes(*key.ml).unwrap();
    let signature = head[ML_AT..SIGNED_END].try_into().unwrap();
    assert!(ml.verify(&head[..MANIFEST], &signature, CONTEXT));
    let slh = fips205::slh_dsa_sha2_256s::PublicKey::try_from_bytes(*key.slh).unwrap();
    let signature = head[MANIFEST..ML_AT].try_into().unwrap();
    assert!(slh.verify(&head[..MANIFEST], &signature, CONTEXT));
    assert!(!slh.verify(&head[..MANIFEST], &signature, b"else"));
}

#[test]
fn a_system_has_a_name_for_people() {
    assert_eq!(
        format!("{}", running()),
        "Toren OS 0.5.2 (2026-12-24, commit 0123456789ab)"
    );
    let odd = System {
        made: 0,
        commit: *b"\x1b[2J\0\0\0\0\0\0\0\0\0\0\0\0",
        ..running()
    };
    assert_eq!(format!("{odd}"), "Toren OS 0.5.2 (commit ?)");
    assert_eq!(commit("0123456789abcdef0"), None);
    assert_eq!(commit("a b"), None);
}

mod notices {
    use super::*;
    use crate::notice::{DAY, MAX_AGE, News, Notice, NoticeKey, Unusable, is_stale};

    const SIGNED: u64 = 1_798_700_000;

    fn notice() -> Notice {
        Notice {
            version: running().version,
            made: running().made,
            head_sha384: Sha384::digest(signed(0).1).into(),
            signed: SIGNED,
        }
    }

    /// The notice key's public file and a notice.
    fn made() -> &'static (Vec<u8>, Vec<u8>) {
        static MADE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
        MADE.get_or_init(|| {
            // The secret of a main key: the two keys differ all the same.
            let key = NoticeSecret::from_secret(&[0; 32]);
            (key.public(), key.sign(&notice()))
        })
    }

    fn open(file: &[u8], newest: u64, now: u64) -> Result<Notice, Unusable> {
        Notice::open(file, &[NoticeKey::parse(&made().0).unwrap()], newest, now)
    }

    #[test]
    fn a_notice_opens_with_its_key_only() {
        let file = &made().1;
        assert_eq!(open(file, 0, SIGNED), Ok(notice()));
        assert_eq!(
            Notice::open(file, &[], 0, SIGNED),
            Err(Unusable::NotGenuine)
        );
        assert_eq!(open(&file[1..], 0, SIGNED), Err(Unusable::NotGenuine));
        let places = (0..MANIFEST)
            .step_by(37)
            .chain((MANIFEST..HEAD).step_by(1_201));
        for at in places.chain([ML_AT, SIGNED_END - 1, SIGNED_END, HEAD - 1]) {
            let mut file = file.clone();
            file[at] ^= 1;
            assert_eq!(
                open(&file, 0, SIGNED),
                Err(Unusable::NotGenuine),
                "byte {at}"
            );
        }
    }

    /// Neither key can do the other's work.
    #[test]
    fn a_notice_key_cannot_sign_an_update() {
        let (public, file) = made();
        assert!(PublicKey::parse(public).is_none());
        assert!(NoticeKey::parse(signed(0).0).is_none());
        // Even if somebody changed what a key file says it is.
        let as_main = [&KEY_MAGIC[..], &public[16..]].concat();
        let as_main = PublicKey::parse(&as_main).unwrap();
        assert!(as_main != key(0));
        assert_eq!(super::open(file, &[as_main]), Err(Refused::NotAnUpdate));
        let update = NoticeSecret::from_secret(&[0; 32]).sign(&notice());
        let mut update = update;
        update[..MANIFEST].copy_from_slice(&manifest().to_bytes());
        assert_eq!(super::open(&update, &[as_main]), Err(Refused::Signature));
        // An update's head, signed with the main key, is no notice.
        let as_notice = [&crate::notice::KEY_MAGIC[..], &signed(0).0[16..]].concat();
        let as_notice = NoticeKey::parse(&as_notice).unwrap();
        assert_eq!(
            Notice::open(signed(0).1, &[as_notice], 0, SIGNED),
            Err(Unusable::NotGenuine)
        );
    }

    #[test]
    fn time_goes_only_forward() {
        let file = &made().1;
        assert!(open(file, SIGNED, SIGNED).is_ok());
        assert_eq!(open(file, SIGNED + 1, SIGNED + 1), Err(Unusable::Older));
        assert!(open(file, 0, SIGNED - DAY).is_ok());
        assert_eq!(open(file, 0, SIGNED - DAY - 1), Err(Unusable::Future));
        // A clock that was set back does not refuse what follows on the newest notice.
        assert!(open(file, SIGNED - DAY, 0).is_ok());
        // An old notice is still genuine; that it is old is said apart.
        assert!(open(file, 0, SIGNED + 100 * DAY).is_ok());
        assert!(!is_stale(SIGNED, SIGNED + MAX_AGE));
        assert!(is_stale(SIGNED, SIGNED + MAX_AGE + 1));
        assert!(!is_stale(SIGNED, 0));
    }

    /// Signed, but with something in it that this version does not know.
    #[test]
    fn what_is_not_known_is_not_passed_over() {
        let secret = NoticeSecret::from_secret(&[0; 32]);
        // The product, the processor, the channel, the number that is 0, and the end.
        for at in [20, 35, 50, 76, MANIFEST - 1] {
            let mut bytes = notice().to_bytes();
            bytes[at] ^= 1;
            let file = secret.0.signed(&bytes, crate::notice::CONTEXT);
            assert_eq!(open(&file, 0, SIGNED), Err(Unusable::Unknown), "byte {at}");
        }
    }

    #[test]
    fn a_fetched_file_says_what_is_new() {
        let file = [&made().1, signed(0).1].concat();
        let older = System {
            made: 1,
            ..running()
        };
        let read = |file: &[u8], main: u8, system: &System, now: u64| {
            let notices = [NoticeKey::parse(&made().0).unwrap()];
            crate::notice::read(file, &notices, &[key(main)], system, 0, now).map(|(_, news)| news)
        };
        assert_eq!(read(&file, 0, &running(), SIGNED), Ok(News::None));
        assert_eq!(read(&file, 0, &older, SIGNED), Ok(News::Newer(manifest())));
        let late = SIGNED + MAX_AGE + 1;
        assert_eq!(read(&file, 0, &running(), late), Ok(News::Stale));
        assert_eq!(read(&file, 0, &older, late), Ok(News::Newer(manifest())));
        // A version that this Toren's main key did not sign is never told of, nor a head that was changed.
        assert_eq!(read(&file, 1, &older, SIGNED), Err(Unusable::NotGenuine));
        let mut changed = file.clone();
        changed[HEAD + 40] ^= 1;
        assert_eq!(read(&changed, 0, &older, SIGNED), Err(Unusable::NotGenuine));
        assert_eq!(
            read(&file[1..], 0, &older, SIGNED),
            Err(Unusable::NotGenuine)
        );
    }

    #[test]
    fn only_what_the_main_key_signed_is_named() {
        let head = signed(0).1;
        assert_eq!(notice().named(head, &[key(0)]), Ok(manifest()));
        assert_eq!(notice().named(head, &[key(1)]), Err(Refused::Signature));
        assert_eq!(
            notice().named(signed(1).1, &[key(1)]),
            Err(Refused::Damaged)
        );
        let lie = Notice {
            version: Version([9, 0, 0]),
            ..notice()
        };
        assert_eq!(lie.named(head, &[key(0)]), Err(Refused::Malformed));
        assert!(!notice().is_news(&running()));
        assert!(lie.is_news(&running()));
        assert!(
            !Notice {
                made: 1,
                ..notice()
            }
            .is_news(&running())
        );
    }
}

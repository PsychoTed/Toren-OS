// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

const OUTPUT: Output = Output {
    width: 1280,
    height: 800,
};
const TRAY: Rect = Rect(1060, 8, 104, 24);
const NOW: u64 = 100 * SECOND;
const ENTER: u16 = 0x1c;
const ESCAPE: u16 = 0x01;
const TAB: u16 = 0x0f;
const DOWN: u16 = 0x150;

/// Answers as `vm-host` would.
struct Service {
    status: u8,
    flags: u8,
    joined: Vec<u8>,
    known: Vec<u8>,
    nearby: Vec<u8>,
    remember: u8,
    /// Every request but those for the state.
    heard: Vec<(u32, Vec<u8>)>,
}

impl Service {
    fn new(networks: &[(&str, u8, u8)]) -> Self {
        let mut nearby = vec![networks.len() as u8];
        for (name, login, strength) in networks {
            nearby.push(name.len() as u8);
            nearby.extend(name.as_bytes());
            nearby.extend([*login, *strength]);
        }
        Self {
            status: wp::IDLE,
            flags: 0,
            joined: Vec::new(),
            known: Vec::new(),
            nearby,
            remember: wp::POSSIBLE,
            heard: Vec::new(),
        }
    }

    /// Everything the panel wants to ask at `now`.
    fn serve(&mut self, panel: &mut Panel, now: u64) {
        for _ in 0..20 {
            let mut request = [0; wp::JOIN_MAX];
            let Some((op, length)) = panel.next(now, &mut request) else {
                return;
            };
            let request = &request[..length];
            if op != wp::STATE {
                self.heard.push((op, request.to_vec()));
            }
            let answer = match op {
                wp::STATE => [&[self.status | self.flags], &self.joined[..]].concat(),
                wp::LIST => self.known.clone(),
                wp::NEARBY => self.nearby.clone(),
                wp::JOIN => {
                    assert!(wp::is_join(request));
                    self.joined = wp::name(request).to_vec();
                    self.status = if self.joined.is_empty() {
                        wp::IDLE
                    } else {
                        wp::WAITING
                    };
                    vec![]
                }
                wp::JOIN_KNOWN => {
                    self.joined = request.to_vec();
                    self.status = wp::WAITING;
                    vec![wp::KEPT]
                }
                wp::REMEMBER if request == [1] => vec![wp::KEPT],
                wp::CAN_REMEMBER => vec![self.remember],
                _ => vec![],
            };
            panel.answered(op, Some(&answer), now);
        }
        panic!("the panel never stops asking");
    }

    fn asked(&self, op: u32) -> Vec<&[u8]> {
        let of = self.heard.iter().filter(|heard| heard.0 == op);
        of.map(|heard| &heard.1[..]).collect()
    }
}

fn opened(service: &mut Service) -> Panel {
    let mut panel = Panel::new(true);
    panel.open(Keyboard::new(Layout::Us), Layout::Us, NOW);
    service.serve(&mut panel, NOW);
    panel
}

fn tap(panel: &mut Panel, scancode: u16) {
    for pressed in [true, false] {
        assert!(panel.key(KeyEvent { scancode, pressed }));
    }
}

fn click(panel: &mut Panel, hit: Hit) {
    let place = panel.place(TRAY, OUTPUT).unwrap();
    let Rect(x, y, w, h) = match hit {
        Hit::Row(number) => panel.rows(place).find(|row| row.0 == number).unwrap().1,
        Hit::Button(b) => panel.buttons(place).find(|x| x.1 == b).unwrap().0,
        Hit::Panel => Rect(place.0, place.1, 2, 2),
        Hit::Outside => Rect(0, 0, 2, 2),
    };
    let at = Point(x + w / 2, y + h / 2);
    assert_eq!(panel.hit(place, at), hit);
    assert!(panel.button(true, Some(place), at));
    let place = panel.place(TRAY, OUTPUT);
    assert!(panel.button(false, place, at));
}

/// "aaaaaaaa"
fn type_password(panel: &mut Panel) {
    for _ in 0..8 {
        tap(panel, 0x1e);
    }
}

#[test]
fn opening_looks_for_networks_and_shows_what_is_known_about_them() {
    let mut service = Service::new(&[("home", 1, 90), ("cafe", 0, 50), ("office", 2, 20)]);
    service.known = b"\x04home".to_vec();
    let panel = opened(&mut service);
    let labels: Vec<_> = panel.networks().map(|n| n.label()).collect();
    assert_eq!(
        labels,
        [
            Some("wifi-row-known"),
            Some("wifi-row-open"),
            Some("wifi-row-other")
        ]
    );
    assert_eq!(service.asked(wp::LOOK).len(), 1);
    assert_eq!(
        (panel.state().0, panel.note(), panel.sign()),
        ("wifi-idle", None, Wifi::Off)
    );
}

#[test]
fn a_closed_panel_only_asks_for_the_state_and_seldom() {
    let mut service = Service::new(&[]);
    let mut panel = Panel::new(true);
    service.serve(&mut panel, NOW);
    assert!(service.heard.is_empty());
    assert_eq!(panel.deadline(), Some(NOW + CLOSED_NS));
    assert!(
        panel
            .next(NOW + CLOSED_NS - 1, &mut [0; wp::JOIN_MAX])
            .is_none()
    );

    let mut nobody = Panel::new(false);
    assert_eq!(nobody.deadline(), None);
    nobody.open(Keyboard::new(Layout::Us), Layout::Us, NOW);
    assert_eq!(nobody.state().0, "wifi-no-service");
    assert_eq!(nobody.next(NOW, &mut [0; wp::JOIN_MAX]), None);
    tap(&mut nobody, ESCAPE);
    assert!(!nobody.is_open());
}

#[test]
fn a_new_network_is_remembered_however_long_it_takes_to_join() {
    let mut service = Service::new(&[("cafe", 0, 90), ("home", 1, 50)]);
    let mut panel = opened(&mut service);
    click(&mut panel, Hit::Row(1));
    assert_eq!(panel.page(), Page::Password);
    service.serve(&mut panel, NOW);
    // Too short.
    tap(&mut panel, 0x1e);
    tap(&mut panel, ENTER);
    assert_eq!((panel.note(), panel.typed()), (Some("wifi-short"), 1));
    tap(&mut panel, 0x0e);
    assert_eq!(panel.typed(), 0);
    type_password(&mut panel);
    tap(&mut panel, ENTER);
    service.serve(&mut panel, NOW);
    assert_eq!(service.asked(wp::JOIN), [b"\x04home\x08aaaaaaaa"]);
    assert_eq!((panel.page(), panel.password), (Page::List, [0; 63]));
    assert_eq!(
        (panel.state().0, panel.sign()),
        ("wifi-joining", Wifi::Joining)
    );

    // The panel is closed, and it takes longer than the panel waits for.
    panel.close();
    service.status = wp::JOINING;
    service.serve(&mut panel, NOW + JOIN_NS + SECOND);
    assert!(service.asked(wp::REMEMBER).is_empty());
    service.status = wp::JOINED;
    let later = NOW + 2 * JOIN_NS;
    service.serve(&mut panel, later);
    service.serve(&mut panel, later + JOIN_NS);
    assert_eq!(service.asked(wp::REMEMBER), [[1]]);
    assert_eq!(service.asked(wp::CAN_REMEMBER), [b"home"]);
}

/// Picks the only network, types a password, and answers what the box is then.
fn typed(service: &mut Service) -> (Panel, Option<bool>) {
    let mut panel = opened(service);
    click(&mut panel, Hit::Row(0));
    service.serve(&mut panel, NOW);
    type_password(&mut panel);
    let keeps = panel.keeps();
    (panel, keeps)
}

#[test]
fn the_box_decides_if_the_network_is_remembered() {
    for (presses, kept) in [(0, true), (1, false), (2, true)] {
        let mut service = Service::new(&[("home", 1, 50)]);
        service.remember = wp::POSSIBLE_PLAIN;
        let (mut panel, keeps) = typed(&mut service);
        assert_eq!((keeps, panel.note()), (Some(true), Some("wifi-readable")));
        for press in 0..presses {
            if press == 0 {
                tap(&mut panel, TAB);
                assert_eq!((panel.keeps(), panel.note()), (Some(false), None));
            } else {
                click(&mut panel, Hit::Button(Button::Keep));
            }
        }
        assert_eq!((panel.keeps(), panel.typed()), (Some(kept), 8));
        click(&mut panel, Hit::Button(Button::Connect));
        service.serve(&mut panel, NOW);
        // A wrong password leaves the box as it was.
        service.status = wp::WRONG_PASSWORD;
        service.serve(&mut panel, NOW + SECOND);
        assert_eq!(
            (panel.page(), panel.note(), panel.keeps()),
            (Page::Password, Some("wifi-wrong"), Some(kept))
        );
        assert!(service.asked(wp::REMEMBER).is_empty());
        type_password(&mut panel);
        tap(&mut panel, ENTER);
        service.serve(&mut panel, NOW + SECOND);
        service.status = wp::JOINED;
        service.serve(&mut panel, NOW + 2 * SECOND);
        assert_eq!(service.asked(wp::REMEMBER).len(), usize::from(kept));
        assert_eq!(
            (panel.page(), panel.sign(), panel.note()),
            (Page::List, Wifi::Joined, kept.then_some("wifi-remembered"))
        );
    }
}

#[test]
fn a_disk_that_cannot_keep_it_has_no_box_and_says_why() {
    for (why, note) in [
        (wp::NO_DISK, "wifi-no-disk"),
        (wp::FULL, "wifi-full"),
        (wp::NOT_SAVED, "wifi-not-saved"),
    ] {
        let mut service = Service::new(&[("home", 1, 50)]);
        service.remember = why;
        let (mut panel, keeps) = typed(&mut service);
        assert_eq!((keeps, panel.note()), (None, Some(note)));
        let place = panel.place(TRAY, OUTPUT).unwrap();
        assert!(panel.buttons(place).all(|b| b.1 != Button::Keep));
        tap(&mut panel, TAB);
        tap(&mut panel, ENTER);
        service.serve(&mut panel, NOW);
        service.status = wp::JOINED;
        service.serve(&mut panel, NOW + SECOND);
        assert!(service.asked(wp::REMEMBER).is_empty());
        click(&mut panel, Hit::Button(Button::Leave));
        service.serve(&mut panel, NOW + 2 * SECOND);
        assert_eq!(service.asked(wp::JOIN).last(), Some(&&[0, 0][..]));
        assert_eq!((panel.state().0, panel.sign()), ("wifi-idle", Wifi::Off));
    }
}

#[test]
fn another_network_that_is_joined_instead_is_not_remembered() {
    let mut service = Service::new(&[("home", 1, 50)]);
    let (mut panel, _) = typed(&mut service);
    tap(&mut panel, ENTER);
    service.serve(&mut panel, NOW);
    // The terminal asked for this one meanwhile.
    service.joined = b"cafe".to_vec();
    service.status = wp::JOINED;
    service.serve(&mut panel, NOW + SECOND);
    assert!(service.asked(wp::REMEMBER).is_empty());
}

#[test]
fn known_and_open_networks_need_one_click_and_others_cannot_be_joined() {
    let mut service = Service::new(&[("home", 1, 90), ("cafe", 0, 50), ("office", 2, 20)]);
    service.known = b"\x04home".to_vec();
    let mut panel = opened(&mut service);
    click(&mut panel, Hit::Row(2));
    assert_eq!(
        (panel.page(), panel.note()),
        (Page::List, Some("wifi-other"))
    );
    click(&mut panel, Hit::Row(1));
    service.serve(&mut panel, NOW);
    assert_eq!(service.asked(wp::JOIN), [b"\x04cafe\x00"]);
    service.status = wp::JOINED;
    service.serve(&mut panel, NOW + SECOND);
    assert!(service.asked(wp::REMEMBER).is_empty());

    for _ in 0..2 {
        tap(&mut panel, 0x148);
    }
    tap(&mut panel, ENTER);
    service.serve(&mut panel, NOW + SECOND);
    assert_eq!(service.asked(wp::JOIN_KNOWN), [b"home"]);
    // The password was changed at the access point.
    service.status = wp::WRONG_PASSWORD;
    service.joined.clear();
    service.serve(&mut panel, NOW + 2 * SECOND);
    assert_eq!(
        (panel.page(), panel.note()),
        (Page::Password, Some("wifi-wrong"))
    );
    assert_eq!(panel.target().bytes(), b"home");
}

#[test]
fn nothing_typed_is_left_or_sent_after_going_back() {
    let mut service = Service::new(&[("home", 1, 90)]);
    let mut panel = opened(&mut service);
    for leave in 0..4 {
        panel.open(Keyboard::new(Layout::Us), Layout::Us, NOW);
        click(&mut panel, Hit::Row(0));
        type_password(&mut panel);
        match leave {
            0 => tap(&mut panel, ESCAPE),
            1 => click(&mut panel, Hit::Outside),
            2 => panel.interrupt(),
            _ => {
                // Before the worker had time to take it.
                tap(&mut panel, ENTER);
                tap(&mut panel, ESCAPE);
            }
        }
        assert_eq!((panel.password, panel.typed()), ([0; 63], 0));
        service.serve(&mut panel, NOW);
    }
    assert!(service.asked(wp::JOIN).is_empty());
}

#[test]
fn keys_stay_with_the_panel_until_they_come_up() {
    let mut service = Service::new(&[]);
    let mut panel = opened(&mut service);
    let key = |scancode, pressed| KeyEvent { scancode, pressed };
    // This one went down in a window.
    assert!(!panel.key(key(0x1e, false)));
    assert!(panel.key(key(ESCAPE, true)));
    assert!(!panel.is_open());
    assert!(panel.key(key(ESCAPE, true)));
    assert!(panel.key(key(ESCAPE, false)));
    assert!(!panel.key(key(ESCAPE, true)));
}

#[test]
fn a_held_enter_does_not_answer_the_next_page() {
    let mut service = Service::new(&[("home", 1, 90)]);
    let mut panel = opened(&mut service);
    tap(&mut panel, DOWN);
    for _ in 0..3 {
        let event = KeyEvent {
            scancode: ENTER,
            pressed: true,
        };
        assert!(panel.key(event));
    }
    assert_eq!((panel.page(), panel.note()), (Page::Password, None));
}

#[test]
fn no_card_and_no_answer_end_the_search() {
    let mut service = Service::new(&[]);
    service.nearby.clear();
    service.status = wp::NO_CARD;
    let mut panel = opened(&mut service);
    assert_eq!(panel.state().0, "wifi-starting");
    service.serve(&mut panel, NOW + CARD_NS + SECOND);
    assert_eq!((panel.state().0, panel.note()), ("wifi-no-card", None));

    panel.answered(wp::STATE, None, NOW);
    assert_eq!(
        (panel.state().0, panel.sign()),
        ("wifi-broken", Wifi::Unknown)
    );

    service.status = wp::IDLE;
    let mut panel = opened(&mut service);
    for second in 1..20 {
        service.serve(&mut panel, NOW + second * SECOND);
    }
    assert_eq!(panel.note(), Some("wifi-broken"));

    // A list that is none.
    service.nearby = b"\xc8\x01\x02".to_vec();
    let mut panel = opened(&mut service);
    assert_eq!(
        (panel.networks().count(), panel.note()),
        (0, Some("wifi-none"))
    );
    service.serve(&mut panel, NOW + SECOND);
}

#[test]
fn names_show_only_letters_that_the_font_has() {
    let shown = |name: &[u8]| Name::new(name).show(&mut [0; 32]).to_owned();
    assert_eq!(shown("Kafé Åäö".as_bytes()), "Kafé Åäö");
    assert_eq!(
        shown("a\u{200b}b\u{202e}c\u{ad}\n\u{85}".as_bytes()),
        "a?b?c???"
    );
    assert_eq!(shown(b"\xff\xfeok\xc3"), "??ok?");
    assert_eq!(shown(&[0xff; 32]), "?".repeat(32));
}

#[test]
fn the_panel_stays_on_every_screen_and_many_networks_scroll() {
    let names: Vec<_> = (0..32).map(|n| format!("network {n}")).collect();
    let networks: Vec<_> = names.iter().map(|n| (n.as_str(), 1, 50)).collect();
    let mut service = Service::new(&networks);
    let mut panel = opened(&mut service);
    for (width, height) in [
        (1280, 800),
        (640, 480),
        (512, 384),
        (427, 240),
        (7680, 4320),
    ] {
        for (x, y) in [(0, 8), (width - 104, 8), (width / 2, height - 24)] {
            let output = Output { width, height };
            let place = panel.place(Rect(x, y, 104, 24), output).unwrap();
            let screen = Rect(0, 0, width, height);
            assert_eq!(place.intersect(screen), Some(place), "{width}x{height}");
            assert!(place.1 >= TRUST_MARGIN || height < 300, "{place:?}");
            for (_, rect, _) in panel.rows(place) {
                assert_eq!(rect.intersect(place), Some(rect));
                assert!(panel.buttons(place).all(|b| b.0.intersect(rect).is_none()));
            }
        }
    }
    let place = panel.place(TRAY, OUTPUT);
    assert_eq!(panel.rows(place.unwrap()).count(), ROWS);
    for _ in 0..12 {
        tap(&mut panel, DOWN);
    }
    assert_eq!((panel.selected(), panel.scroll), (Some(11), 4));
    let inside = Point(place.unwrap().0 + 50, place.unwrap().1 + 100);
    assert!(panel.wheel(-20, place, inside));
    assert_eq!(panel.scroll, 24);
    assert!(panel.wheel(1, place, inside));
    assert_eq!(panel.scroll, 21);
    assert!(!panel.wheel(1, place, Point(0, 700)));
}

#[test]
fn a_new_list_does_not_move_under_a_press() {
    let mut service = Service::new(&[("home", 1, 90), ("cafe", 0, 50)]);
    let mut panel = opened(&mut service);
    tap(&mut panel, DOWN);
    click(&mut panel, Hit::Button(Button::Search));
    let place = panel.place(TRAY, OUTPUT);
    let Rect(x, y, ..) = panel.rows(place.unwrap()).next().unwrap().1;
    panel.button(true, place, Point(x, y));
    service.nearby = Service::new(&[("cafe", 0, 90), ("home", 1, 50)]).nearby;
    service.serve(&mut panel, NOW);
    panel.button(false, place, Point(x, y));
    service.serve(&mut panel, NOW);
    assert!(service.asked(wp::JOIN).is_empty());
    // The marked network is still the same one.
    assert_eq!(panel.selected(), Some(1));
}

#[test]
fn every_text_fits() {
    let letters = |id: &'static str| {
        crate::i18n::all(id).map(move |text| {
            assert_ne!(text, id);
            text.chars().count() as u32 * 8
        })
    };
    for id in [
        "wifi-no-service",
        "wifi-broken",
        "wifi-starting",
        "wifi-no-card",
        "wifi-lost",
        "wifi-idle",
        "wifi-cable",
        "wifi-less-protected",
        "wifi-searching",
        "wifi-none",
        "wifi-short",
        "wifi-wrong",
        "wifi-not-found",
        "wifi-slow",
        "wifi-other",
        "wifi-remembered",
        "wifi-readable",
        "wifi-no-disk",
        "wifi-full",
        "wifi-not-saved",
        "wifi-password",
    ] {
        assert!(letters(id).all(|width| width <= WIDTH - 24), "{id}");
    }
    for id in ["wifi-search", "wifi-leave", "wifi-connect", "wifi-back"] {
        assert!(letters(id).all(|width| width <= BUTTON - 16), "{id}");
    }
    assert!(letters("wifi-keep").all(|width| width <= WIDTH - 16 - 26));
    // Beside the longest name.
    for id in [
        "wifi-row-joined",
        "wifi-row-known",
        "wifi-row-open",
        "wifi-row-other",
    ] {
        assert!(
            letters(id).all(|width| width + 32 * 7 + 36 + 16 <= WIDTH - 16),
            "{id}"
        );
    }
}

#[test]
fn says_when_the_cable_is_used() {
    let mut service = Service::new(&[]);
    let mut panel = Panel::new(true);
    service.status = wp::JOINED;
    service.joined = b"Home".to_vec();
    service.serve(&mut panel, NOW);
    assert_eq!(panel.note(), None);
    service.flags = wp::CABLE;
    service.serve(&mut panel, NOW + 60 * SECOND);
    assert_eq!(panel.note(), Some("wifi-cable"));
    assert_eq!(panel.state().0, "wifi-joined");
    assert_eq!(panel.sign(), Wifi::Joined);
}

#[test]
fn says_when_the_card_is_less_protected_and_makes_room_for_it() {
    let mut service = Service::new(&[]);
    let mut panel = opened(&mut service);
    let before = panel.place(TRAY, OUTPUT).unwrap();
    assert_eq!(panel.warning(), None);
    service.flags = wp::EXPOSED;
    service.serve(&mut panel, NOW + 60 * SECOND);
    assert_eq!(panel.warning(), Some("wifi-less-protected"));
    let after = panel.place(TRAY, OUTPUT).unwrap();
    assert_eq!(after.3, before.3 + WARNING);
    assert_eq!(panel.state().0, "wifi-idle");
}

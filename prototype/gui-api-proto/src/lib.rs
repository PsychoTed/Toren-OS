// SPDX-License-Identifier: MIT OR Apache-2.0

//! Prototype of the close and resize flows from `docs/PROPOSAL-GUI-API.md`
//! (PR 247), for design evaluation only. Not product code.
//!
//! Models:
//! * `CloseRequested` + `answer_close(Close/KeepOpen/Pending)`, including
//!   the GUI-047 rule (a second user close on a Pending window goes
//!   straight to the "not responding" prompt), GUI-048 (the same for an
//!   unanswered request, so a silent app cannot hold a window open
//!   forever), GUI-044 (the surface is only destroyed after the user
//!   confirms that prompt), GUI-049 (the prompt has a "wait" choice,
//!   and a later KeepOpen answer dismisses it) and GUI-051 ("wait"
//!   only hides the prompt; the outstanding close request stays so the
//!   app's later answer still lands).
//! * `Configure` with an explicit `configure_serial` ack on `Submit`,
//!   including the zero-damage state-only ack (GUI-041, GUI-045) and
//!   GUI-050 (zero damage with no serial is rejected; zero damage with
//!   a stale serial is ignored as a race, like every stale serial).
//! * Title sanitization by Unicode property (GUI-046).
//!
//! Reuses `toren_gui_proto::Rejection` from `gui/proto` so the rejection
//! vocabulary matches the real protocol crate:
//!
//! ```text
//! pub enum Rejection {
//!     Malformed = 1,
//!     Session = 2,
//!     NoEvent = 3,
//!     PixelTransportUnavailable = 4,
//!     BufferBudget = 5,
//!     UnknownBuffer = 6,
//! }
//! ```
//!
//! The real codec cannot be reused wholesale, and that is part of what
//! this prototype evaluates: `ClientEvent::Submit` in `gui/proto` has no
//! `configure_serial` field (its reserved slot is decoded as
//! `memory_object_attachment` and must be zero in v3), and `Damage`
//! carries four u32 fields with a private `valid()` that requires
//! non-zero width and height, so a zero-damage ack needs a protocol
//! version bump (proposal section 2.3 step 5). Both are modeled here as
//! `configure_serial: Option<Serial>` and `damage: Option<Rect>`.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use toren_gui_proto::Rejection;

/// Maximum title length the compositor enforces (GUI-046).
pub const MAX_TITLE_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct WindowId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Serial(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowState {
    Normal,
    Maximized,
    Fullscreen,
    Tiled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseDecision {
    Close,
    KeepOpen,
    Pending,
}

/// Non-zero damage rectangle. `None` on `Submit` means zero damage: legal
/// only as a state-only configure ack (proposal section 2.3 step 5). The
/// real codec's `Damage` requires non-zero width and height.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn valid(self) -> bool {
        self.width != 0 && self.height != 0
    }
}

/// Event the compositor delivers to the client (protocol v4 model).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClientEvent {
    CloseRequested { serial: Serial },
    Configure {
        serial: Serial,
        width: u32,
        height: u32,
        state: WindowState,
    },
    /// Generic teardown notification (GUI-045): any reason the surface
    /// goes away produces exactly one of these.
    SurfaceClosed,
    Rejected(Rejection),
}

/// Message the client sends to the compositor (protocol v4 model).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClientMessage {
    AnswerClose {
        serial: Serial,
        decision: CloseDecision,
    },
    Submit {
        frame: u64,
        buffer: u64,
        /// `None` = zero damage, only legal as a state-only configure ack.
        damage: Option<Rect>,
        /// `None` = 0 on the wire: a normal commit, no configure ack.
        configure_serial: Option<Serial>,
    },
    SetTitle { title: String },
}

/// One window's state inside the fake compositor.
#[derive(Debug)]
pub struct Window {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub state: WindowState,
    pub alive: bool,
    /// Serial of the outstanding CloseRequested, if any. The proposal
    /// distinguishes "Awaiting" (sent, no answer yet) from "Pending"
    /// (the app answered Pending); while no timer is modeled the two
    /// behave identically (a second user close reaches the prompt either
    /// way, and an answer on the serial is accepted either way), so this
    /// model collapses them into one state. They diverge once a timeout
    /// exists: Pending stops the timer once (GUI-047), while Awaiting
    /// runs until it fires.
    pub pending_close: Option<Serial>,
    pending_configure: Option<PendingConfigure>,
    prompt_shown: bool,
}

#[derive(Clone, Copy, Debug)]
struct PendingConfigure {
    serial: Serial,
    width: u32,
    height: u32,
    state: WindowState,
}

/// Fake in-memory compositor. No kernel, no IPC, no pixels.
#[derive(Debug, Default)]
pub struct Compositor {
    next_serial: u64,
    windows: HashMap<WindowId, Window>,
    to_client: Vec<ClientEvent>,
    from_client: Vec<(WindowId, ClientMessage)>,
}

impl Compositor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_window(&mut self, id: WindowId, width: u32, height: u32) {
        self.windows.insert(
            id,
            Window {
                title: String::new(),
                width,
                height,
                state: WindowState::Normal,
                alive: true,
                pending_close: None,
                pending_configure: None,
                prompt_shown: false,
            },
        );
    }

    /// Queue a client message; `pump` processes it, like the real
    /// notification-driven receive loop.
    pub fn send(&mut self, id: WindowId, message: ClientMessage) {
        self.from_client.push((id, message));
    }

    /// Process all queued client messages. Rejections are delivered to
    /// the client as `ClientEvent::Rejected`, mirroring the real server,
    /// where "malformed requests receive a rejection".
    pub fn pump(&mut self) {
        for (id, message) in std::mem::take(&mut self.from_client) {
            if let Err(reason) = self.apply(id, message) {
                self.to_client.push(ClientEvent::Rejected(reason));
            }
        }
    }

    fn apply(&mut self, id: WindowId, message: ClientMessage) -> Result<(), Rejection> {
        // Unknown or dead window: ignore. The real server scopes failures
        // to one client instead of failing globally.
        let Some(window) = self.windows.get_mut(&id).filter(|w| w.alive) else {
            return Ok(());
        };
        match message {
            ClientMessage::AnswerClose { serial, decision } => {
                // Stale or unknown serial: ignore, not reject (GUI-045).
                // The app answered a request that raced with a state
                // change; that is a race, not a protocol violation.
                if window.pending_close != Some(serial) {
                    return Ok(());
                }
                match decision {
                    CloseDecision::Close => {
                        window.alive = false;
                        window.pending_close = None;
                        self.to_client.push(ClientEvent::SurfaceClosed);
                    }
                    CloseDecision::KeepOpen => {
                        // The window lives; the prompt comes down too
                        // (GUI-049).
                        window.pending_close = None;
                        window.prompt_shown = false;
                    }
                    CloseDecision::Pending => {
                        // Stops the not-responding handling once (GUI-047);
                        // a second user close then goes to the prompt.
                        window.pending_close = Some(serial);
                    }
                }
                Ok(())
            }
            ClientMessage::Submit {
                frame,
                buffer,
                damage,
                configure_serial,
            } => {
                // Mirrors the real codec's `nonzero` guards.
                if frame == 0 || buffer == 0 {
                    return Err(Rejection::Malformed);
                }
                if let Some(rect) = damage {
                    // Mirrors `Damage::valid`: width and height non-zero.
                    if !rect.valid() {
                        return Err(Rejection::Malformed);
                    }
                }
                // Configure ack: only on a matching serial (GUI-045).
                let matching = window
                    .pending_configure
                    .filter(|pc| configure_serial.is_some_and(|s| pc.serial == s));
                if let Some(pc) = matching {
                    // Zero damage is only legal as a state-only ack:
                    // the size did not change, so there is nothing
                    // new to draw (proposal section 2.3 step 5). A
                    // size change requires a frame at the new size.
                    if damage.is_none()
                        && (pc.width != window.width || pc.height != window.height)
                    {
                        return Err(Rejection::Malformed);
                    }
                    window.pending_configure = None;
                    window.width = pc.width;
                    window.height = pc.height;
                    window.state = pc.state;
                } else if configure_serial.is_none() && damage.is_none() {
                    // Zero damage with no serial at all: rejected.
                    // Today's codec requires non-zero damage
                    // (`Damage::valid`). A stale or unknown serial is a
                    // different case: the message is ignored as a race
                    // from a correct client (GUI-050), like every other
                    // stale serial.
                    return Err(Rejection::Malformed);
                }
                // Otherwise: non-zero damage is a normal frame (a stale
                // serial never acks but the frame stands), and zero
                // damage with a stale serial is an ignored no-op with no
                // ack and no state change (GUI-050).
                Ok(())
            }
            ClientMessage::SetTitle { title } => {
                // The compositor independently rejects anything over 128
                // bytes, so a raw-protocol client cannot smuggle a longer
                // title (GUI-046).
                if title.len() > MAX_TITLE_BYTES {
                    return Err(Rejection::Malformed);
                }
                window.title = sanitize_title(&title);
                Ok(())
            }
        }
    }

    /// The user closes the window (title-bar control, shortcut, task
    /// list).
    pub fn request_close(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id).filter(|w| w.alive) else {
            return;
        };
        if window.pending_close.is_some() {
            // A close request is already outstanding and unanswered.
            // GUI-047 and GUI-048: a second user close goes straight to
            // the compositor-drawn "not responding - close anyway /
            // wait" prompt, whether the app answered Pending or nothing
            // at all. No second CloseRequested is sent, and a silent app
            // cannot hold a closed window open forever.
            window.prompt_shown = true;
        } else {
            self.next_serial += 1;
            let serial = Serial(self.next_serial);
            window.pending_close = Some(serial);
            self.to_client.push(ClientEvent::CloseRequested { serial });
        }
    }

    /// The user confirmed the "not responding" prompt (GUI-044): only
    /// this, or an accepted `Close` answer, destroys the surface. A
    /// no-op once the prompt is dismissed (GUI-049).
    pub fn confirm_not_responding(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id).filter(|w| w.alive) else {
            return;
        };
        if window.prompt_shown {
            window.alive = false;
            self.to_client.push(ClientEvent::SurfaceClosed);
        }
    }

    /// The user chose "wait" on the "not responding" prompt (GUI-049):
    /// the prompt is dismissed and the window lives. The outstanding
    /// close request is **kept** (GUI-051): the app may still be showing
    /// its unsaved-changes dialog, and its later `Close` or `KeepOpen`
    /// answer on the serial must land, not be dropped as stale. A second
    /// user close re-shows the prompt.
    pub fn choose_wait(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id).filter(|w| w.alive) else {
            return;
        };
        if window.prompt_shown {
            window.prompt_shown = false;
        }
    }

    /// The compositor decides new geometry. Returns the configure serial
    /// the app must ack on its next `Submit`.
    pub fn send_configure(
        &mut self,
        id: WindowId,
        width: u32,
        height: u32,
        state: WindowState,
    ) -> Option<Serial> {
        let window = self.windows.get_mut(&id).filter(|w| w.alive)?;
        self.next_serial += 1;
        let serial = Serial(self.next_serial);
        window.pending_configure = Some(PendingConfigure {
            serial,
            width,
            height,
            state,
        });
        self.to_client
            .push(ClientEvent::Configure { serial, width, height, state });
        Some(serial)
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    /// Whether the "not responding" prompt is showing for this window.
    pub fn not_responding_prompt(&self, id: WindowId) -> bool {
        self.windows
            .get(&id)
            .is_some_and(|w| w.prompt_shown && w.alive)
    }

    /// The configure serial still awaiting an ack, if any.
    pub fn pending_configure(&self, id: WindowId) -> Option<Serial> {
        self.windows
            .get(&id)
            .and_then(|w| w.pending_configure)
            .map(|pc| pc.serial)
    }

    /// Move everything the compositor sent out, like one IPC turn.
    pub fn take_events(&mut self) -> Vec<ClientEvent> {
        std::mem::take(&mut self.to_client)
    }
}

/// Fake in-memory client: models the app side. `sync` moves everything
/// the compositor sent into the inbox (the IPC transport); tests answer
/// and submit through `Compositor::send` + `Compositor::pump`.
#[derive(Debug, Default)]
pub struct Client {
    inbox: Vec<ClientEvent>,
}

impl Client {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take semantics: the inbox is replaced by everything the compositor
    /// sent since the last sync, mirroring one delivery turn. Call
    /// `clear` first if you want to discard events you have not asserted
    /// on yet.
    pub fn sync(&mut self, compositor: &mut Compositor) {
        self.inbox.clear();
        self.inbox.extend(compositor.take_events());
    }

    pub fn events(&self) -> &[ClientEvent] {
        &self.inbox
    }

    pub fn clear(&mut self) {
        self.inbox.clear();
    }
}

/// Sanitize a title by Unicode property (GUI-046). Drops:
///
/// * **Cc** (control): U+0000..U+001F and U+007F..U+009F
/// * **Bidi_Control**: U+202A..U+202E (LRE, RLE, PDF, LRO, RLO) and
///   U+2066..U+2069 (LRI, RLI, FSI, PDI)
/// * **Zl** (U+2028) and **Zp** (U+2029)
///
/// It does **not** drop Cf: ZWJ (U+200D) and ZWNJ (U+200C) are required
/// for emoji sequences and for Arabic and Indic scripts. The ranges
/// below are the complete set of code points with the dropped
/// properties, enumerated explicitly, not a heuristic list. Spoofing of
/// trust-zone labels is prevented by compositor styling and layout, not
/// by character filtering.
pub fn sanitize_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !is_dropped(*c))
        .collect()
}

fn is_dropped(c: char) -> bool {
    matches!(
        c as u32,
        0x00..=0x1F | 0x7F..=0x9F | 0x2028..=0x202E | 0x2066..=0x2069
    )
}

/// Toolkit-side preparation: sanitize, then truncate to
/// `MAX_TITLE_BYTES` at a character boundary, so the compositor's
/// rejection never fires for toolkit clients (proposal section 2.3).
pub fn toolkit_set_title(title: &str) -> String {
    let sanitized = sanitize_title(title);
    let mut end = sanitized.len();
    while end > MAX_TITLE_BYTES {
        end -= 1;
        while !sanitized.is_char_boundary(end) {
            end -= 1;
        }
    }
    sanitized[..end].to_owned()
}
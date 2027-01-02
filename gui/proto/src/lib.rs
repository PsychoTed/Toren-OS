// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![forbid(unsafe_code)]

pub mod clip;
pub mod control;
pub mod drivers;
pub mod installed;
pub mod library;
mod page;
pub mod pick;
pub mod powerbox;
pub mod shortcut;
mod title;
pub mod windows;
pub use page::Page;
pub use pick::{ObjectKind, PickEnd, PickKind, PickRequest, PickTexts};
pub use title::{MAX_TITLE_BYTES, Title};
#[cfg(feature = "toolkit")]
pub mod toolkit;

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 2;
pub const VERSION: u16 = 29;
/// The largest message in either direction: a pick request (three words,
/// a name, a filter label and an extension list).
pub const MAX_ENCODED: usize = HEADER_SIZE
    + 24
    + pick::MAX_PICK_NAME_BYTES
    + pick::MAX_FILTER_LABEL_BYTES
    + pick::MAX_FILTER_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Damage {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Damage {
    pub fn is_empty(self) -> bool {
        self.x == 0 && self.y == 0 && self.width == 0 && self.height == 0
    }

    fn valid_for_submit(self, configure_serial: u64) -> bool {
        self.valid() || (configure_serial != 0 && self.is_empty())
    }

    /// Whether this rectangle lies inside `area`.
    pub fn within(self, area: Self) -> bool {
        let inside = |start: u32, length: u32, from: u32, size: u32| {
            start >= from
                && start
                    .checked_add(length)
                    .zip(from.checked_add(size))
                    .is_some_and(|(end, limit)| end <= limit)
        };
        inside(self.x, self.width, area.x, area.width)
            && inside(self.y, self.height, area.y, area.height)
    }

    fn valid(self) -> bool {
        self.width != 0
            && self.height != 0
            && self.x.checked_add(self.width).is_some()
            && self.y.checked_add(self.height).is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Key {
    Tab = 1,
    ShiftTab = 2,
    Enter = 3,
    Space = 4,
}

/// A pointer button, numbered as the kernel input queue numbers them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum PointerButton {
    Left = 0,
    Right = 1,
    Middle = 2,
}

/// One pointer event for a window that selected pointer input. Coordinates
/// are in surface pixels and can lie outside the surface while a button
/// pressed inside it is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PointerEvent {
    Motion,
    Press(PointerButton),
    Release(PointerButton),
    /// Wheel steps: positive away from the user. Never zero.
    Wheel(i32),
    /// The pointer left the surface, or the window lost pointer input.
    /// Every button the window saw pressed counts as released.
    Leave,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum CloseDecision {
    Close = 0,
    KeepOpen = 1,
    Pending = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum WindowState {
    Normal = 0,
    Maximized = 1,
    Fullscreen = 2,
    Tiled = 3,
    /// The desktop itself, below all windows and without a frame. The compositor gives it to the one program
    /// that it started for that, and the fourth byte of that window's pixels is how much of the background
    /// they cover (premultiplied).
    Desktop = 4,
}

/// What an app with a title bar of its own asks for, in answer to user input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum WindowAction {
    /// The window follows the pointer until the left button is released.
    /// Only while that button is held after a press in the window.
    Move = 0,
    Minimize = 1,
}

/// The largest window side, in logical pixels, an app may name in a
/// [`SizeSpec`].
pub const MAX_LOGICAL_SIDE: u32 = 16_384;

/// A window size in logical pixels (ADR-0033 section 8). The compositor
/// multiplies by the output scale before it configures the buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogicalSize {
    pub width: u32,
    pub height: u32,
}

/// The size an app asks for: a wish the compositor clamps to the app's own
/// limits and to the work area. A `max` side of zero means no maximum on
/// that axis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SizeSpec {
    pub default: LogicalSize,
    pub min: LogicalSize,
    pub max: LogicalSize,
    /// The app handles Esc itself, so Esc does not leave fullscreen; F11
    /// always does.
    pub uses_escape: bool,
    /// The app draws its title bar itself, with the window buttons in it
    /// (protocol 22, ADR-0070). Decided when the window opens.
    pub own_title: bool,
}

impl SizeSpec {
    /// The size used when an app names none: 600 x 400 (width x height).
    pub const DEFAULT: Self = Self {
        default: LogicalSize {
            width: 600,
            height: 400,
        },
        min: LogicalSize {
            width: 1,
            height: 1,
        },
        max: LogicalSize {
            width: 0,
            height: 0,
        },
        uses_escape: false,
        own_title: false,
    };

    /// Nonzero sides within [`MAX_LOGICAL_SIDE`], and min <= default <=
    /// max on each axis that has a maximum.
    pub fn valid(self) -> bool {
        let axis = |min: u32, default: u32, max: u32| {
            min != 0
                && min <= default
                && default <= MAX_LOGICAL_SIDE
                && (max == 0 || (default <= max && max <= MAX_LOGICAL_SIDE))
        };
        axis(self.min.width, self.default.width, self.max.width)
            && axis(self.min.height, self.default.height, self.max.height)
    }

    /// Clamp a size to this spec's minimum and maximum.
    pub fn clamp(self, size: LogicalSize) -> LogicalSize {
        let axis = |value: u32, min: u32, max: u32| {
            let value = value.max(min);
            if max == 0 { value } else { value.min(max) }
        };
        LogicalSize {
            width: axis(size.width, self.min.width, self.max.width),
            height: axis(size.height, self.min.height, self.max.height),
        }
    }
}

/// A screen in compositor desktop coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Output {
    pub id: u64,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// What the pointer looks like over a window's content (protocol 29). The
/// compositor has these and draws them: an app names one and never sends a
/// picture, nor can it hide the pointer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PointerShape {
    #[default]
    Arrow = 0,
    /// A beam, over text that can be selected or typed in.
    Text = 1,
    /// A hand, over a link.
    Hand = 2,
    /// Something that is dragged to the left and right.
    Horizontal = 3,
    /// Up and down.
    Vertical = 4,
    /// Top left and bottom right.
    Falling = 5,
    /// Bottom left and top right.
    Rising = 6,
}

impl PointerShape {
    pub const ALL: [Self; 7] = [
        Self::Arrow,
        Self::Text,
        Self::Hand,
        Self::Horizontal,
        Self::Vertical,
        Self::Falling,
        Self::Rising,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientEvent {
    Connect,
    NextEvent,
    ReadKey,
    WaitEvent,
    SelectPointer,
    /// Op 42 (protocol 13): tell this window about focus and minimize. The
    /// answer is the current [`CompositorEvent::Activity`]; every change
    /// after that comes as one more from `NextEvent` or `WaitEvent`.
    SelectActivity,
    /// Op 49 (protocol 17): which of its pages the user opened the app for.
    /// The answer is [`CompositorEvent::Page`].
    AskPage,
    /// Op 53 (protocol 20): how many pixels the screen has. The answer is
    /// [`CompositorEvent::Screen`].
    AskScreen,
    /// Op 45 (protocol 14): raise `bits` (not zero) in the notification that
    /// comes along whenever this window has an event to read, so the app can
    /// sleep on it together with its own sources instead of polling.
    SelectWake {
        bits: u64,
    },
    SetTitle(Title),
    /// Op 31: the app's size wish, first after `Connect` or later.
    RequestSize(SizeSpec),
    /// Op 32: ask for a state; fullscreen only in answer to user input.
    RequestState(WindowState),
    /// Op 48 (protocol 16): move or minimize the window, only in answer to
    /// user input.
    RequestAction(WindowAction),
    /// Op 62 (protocol 29): what the pointer looks like over this window's
    /// content from now on. The answer is `StateRequested`.
    SetPointer(PointerShape),
    /// Ops 35-38 (protocol 12, ADR-0037): ask for a file pick. The op is
    /// the request's kind; its texts stay in the message
    /// ([`PickTexts::of`], [`ClientMessage::encode_pick`]).
    Pick(PickRequest),
    GetOutput {
        index: u32,
    },
    RegisterBuffer {
        buffer: u64,
    },
    /// The buffer holds the whole frame; `damage` is what changed since the
    /// frame before it on this connection (protocol 14). A frame that answers
    /// a `Configure` damages the whole window or, for a state change alone,
    /// nothing.
    Submit {
        frame: u64,
        buffer: u64,
        configure_serial: u64,
        damage: Damage,
    },
    CloseAnswer {
        serial: u64,
        decision: CloseDecision,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompositorEvent {
    Connected,
    SurfaceClosed,
    TitleSet,
    /// `width` x `height` are physical buffer pixels; `scale` is the
    /// output's scale in percent (100-400, protocol 11, ADR-0033 section
    /// 8): the app lays out in logical pixels and draws at this scale.
    Configure {
        width: u32,
        height: u32,
        serial: u64,
        state: WindowState,
        scale: u16,
    },
    CloseRequested {
        serial: u64,
    },
    DrawNext,
    Hidden,
    Presented {
        frame: u64,
        monotonic_ns: u64,
    },
    Discarded {
        frame: u64,
    },
    Released {
        frame: u64,
    },
    Input(Key),
    KeyInput {
        code: u16,
        pressed: bool,
    },
    PointerSelected,
    /// Op 46 (protocol 14): the answer to `SelectWake`.
    WakeSelected,
    /// Op 43 (protocol 13): the window's focus and minimize state, after
    /// `SelectActivity`. A minimized window is never focused.
    Activity {
        focused: bool,
        minimized: bool,
    },
    /// Op 50 (protocol 17): the answer to `AskPage`.
    Page(Page),
    /// Op 54 (protocol 20): the answer to `AskScreen`, the screen's own columns and rows. The
    /// desktop may be drawn in fewer (`display.resolution`).
    Screen {
        width: u32,
        height: u32,
    },
    /// Op 33: the size wish was recorded. The size itself arrives in a
    /// `Configure`.
    SizeRequested,
    /// Op 34: the state request was accepted; a `Configure` follows. Also
    /// the answer to `RequestAction` and `SetPointer`, which have none.
    StateRequested,
    /// Op 39: the pick was accepted; its results carry this serial.
    PickStarted {
        serial: u64,
    },
    /// Op 40: one chosen object. Carries exactly one capability for it in
    /// IPC attachment slot zero, and its display name, which stays in the
    /// message ([`pick::chosen_name`], [`CompositorMessage::write_with_handle`]).
    FileChosen {
        serial: u64,
        kind: ObjectKind,
    },
    /// Op 41: the pick is over; no more `FileChosen` for this serial.
    PickEnded {
        serial: u64,
        reason: PickEnd,
    },
    Pointer {
        x: i32,
        y: i32,
        event: PointerEvent,
    },
    ClientBudgetAvailable,
    BufferRegistered {
        buffer: u64,
    },
    Output {
        index: u32,
        output: Option<Output>,
    },
    Rejected(Rejection),
}

/// Application-level status for the control endpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u64)]
pub enum Rejection {
    Malformed = 1,
    Session = 2,
    NoEvent = 3,
    PixelTransportUnavailable = 4,
    BufferBudget = 5,
    UnknownBuffer = 6,
    ResizeDeferred = 7,
    /// The request is valid but not allowed now, such as fullscreen
    /// without a user action.
    NotAllowed = 8,
    /// This window already has a pick open (protocol 12).
    PickerBusy = 9,
    /// The file dialog service is not running (protocol 12).
    Unavailable = 10,
    /// No installed app opens this type of file (protocol 18).
    NoApp = 11,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientMessage {
    pub generation: u64,
    pub event: ClientEvent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompositorMessage {
    pub generation: u64,
    pub event: CompositorEvent,
}

impl ClientMessage {
    pub fn encode(self, output: &mut [u8]) -> Result<usize, DecodeError> {
        let generation = self.generation;
        match self.event {
            ClientEvent::Connect => encode_words(output, 1, &[generation]),
            ClientEvent::NextEvent => encode_words(output, 14, &[generation]),
            ClientEvent::ReadKey => encode_words(output, 25, &[generation]),
            ClientEvent::WaitEvent => encode_words(output, 27, &[generation]),
            ClientEvent::SelectPointer => encode_words(output, 28, &[generation]),
            ClientEvent::SelectActivity => encode_words(output, 42, &[generation]),
            ClientEvent::AskPage => encode_words(output, 49, &[generation]),
            ClientEvent::AskScreen => encode_words(output, 53, &[generation]),
            ClientEvent::SelectWake { bits } => {
                encode_words(output, 45, &[generation, nonzero(bits)?])
            }
            ClientEvent::SetTitle(title) => {
                let text = title.as_str().as_bytes();
                let len = header(output, PROTOCOL, VERSION, 23, 0, 8 + text.len())?;
                output[HEADER_SIZE..HEADER_SIZE + 8].copy_from_slice(&generation.to_le_bytes());
                output[HEADER_SIZE + 8..len].copy_from_slice(text);
                Ok(len)
            }
            ClientEvent::RequestSize(spec) if spec.valid() => encode_words(
                output,
                31,
                &[
                    generation,
                    pair(spec.default.width, spec.default.height),
                    pair(spec.min.width, spec.min.height),
                    pair(spec.max.width, spec.max.height),
                    u64::from(spec.uses_escape) | u64::from(spec.own_title) << 1,
                ],
            ),
            ClientEvent::RequestState(state) if requestable(state) => {
                encode_words(output, 32, &[generation, state as u64])
            }
            ClientEvent::RequestAction(action) => {
                encode_words(output, 48, &[generation, action as u64])
            }
            ClientEvent::SetPointer(shape) => encode_words(output, 62, &[generation, shape as u64]),
            // Without texts; `encode_pick` writes them.
            ClientEvent::Pick(request) => {
                pick::encode_request(output, generation, request, &PickTexts::NONE)
            }
            ClientEvent::GetOutput { index } => {
                encode_words(output, 18, &[generation, u64::from(index)])
            }
            ClientEvent::RegisterBuffer { buffer } => {
                encode_words(output, 16, &[generation, nonzero(buffer)?])
            }
            ClientEvent::CloseAnswer { serial, decision } => {
                encode_words(output, 21, &[generation, nonzero(serial)?, decision as u64])
            }
            ClientEvent::Submit {
                frame,
                buffer,
                configure_serial,
                damage,
            } if frame != 0 && buffer != 0 && damage.valid_for_submit(configure_serial) => {
                encode_words(
                    output,
                    6,
                    &[
                        generation,
                        frame,
                        buffer,
                        configure_serial,
                        pair(damage.x, damage.y),
                        pair(damage.width, damage.height),
                        0,
                    ],
                )
            }
            _ => Err(DecodeError::Value),
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let packet = decode_packet(bytes)?;
        match packet.op {
            1 | 14 | 25 | 27 | 28 | 42 | 49 | 53 => {
                let [generation] = decode_words(packet.payload)?;
                let event = match packet.op {
                    1 => ClientEvent::Connect,
                    14 => ClientEvent::NextEvent,
                    25 => ClientEvent::ReadKey,
                    27 => ClientEvent::WaitEvent,
                    42 => ClientEvent::SelectActivity,
                    49 => ClientEvent::AskPage,
                    53 => ClientEvent::AskScreen,
                    _ => ClientEvent::SelectPointer,
                };
                Ok(Self { generation, event })
            }
            31 => {
                let [generation, default, min, max, flags] = decode_words(packet.payload)?;
                let size = |word| {
                    let (width, height) = split(word);
                    LogicalSize { width, height }
                };
                let spec = SizeSpec {
                    default: size(default),
                    min: size(min),
                    max: size(max),
                    uses_escape: flags & 1 != 0,
                    own_title: flags & 2 != 0,
                };
                if flags > 3 || !spec.valid() {
                    return Err(DecodeError::Value);
                }
                Ok(Self {
                    generation,
                    event: ClientEvent::RequestSize(spec),
                })
            }
            32 => {
                let [generation, state] = decode_words(packet.payload)?;
                let state = window_state(state)?;
                if !requestable(state) {
                    return Err(DecodeError::Value);
                }
                Ok(Self {
                    generation,
                    event: ClientEvent::RequestState(state),
                })
            }
            48 => {
                let [generation, action] = decode_words(packet.payload)?;
                let action = match action {
                    0 => WindowAction::Move,
                    1 => WindowAction::Minimize,
                    _ => return Err(DecodeError::Value),
                };
                Ok(Self {
                    generation,
                    event: ClientEvent::RequestAction(action),
                })
            }
            62 => {
                let [generation, shape] = decode_words(packet.payload)?;
                let shape = usize::try_from(shape).ok();
                let shape = shape.and_then(|n| PointerShape::ALL.get(n));
                Ok(Self {
                    generation,
                    event: ClientEvent::SetPointer(*shape.ok_or(DecodeError::Value)?),
                })
            }
            18 => {
                let [generation, index] = decode_words(packet.payload)?;
                let index = u32::try_from(index).map_err(|_| DecodeError::Value)?;
                Ok(Self {
                    generation,
                    event: ClientEvent::GetOutput { index },
                })
            }
            35..=38 | 44 | 47 | 51 | 52 | 55..=61 => {
                let kind = PickKind::from_op(packet.op).ok_or(DecodeError::Operation)?;
                let (generation, request) = pick::decode_request(kind, packet.payload)?;
                Ok(Self {
                    generation,
                    event: ClientEvent::Pick(request),
                })
            }
            45 => {
                let [generation, bits] = decode_words(packet.payload)?;
                Ok(Self {
                    generation,
                    event: ClientEvent::SelectWake {
                        bits: nonzero(bits)?,
                    },
                })
            }
            16 => {
                let [generation, buffer] = decode_words(packet.payload)?;
                Ok(Self {
                    generation,
                    event: ClientEvent::RegisterBuffer {
                        buffer: nonzero(buffer)?,
                    },
                })
            }
            21 => {
                let [generation, serial, decision] = decode_words(packet.payload)?;
                let decision = match decision {
                    0 => CloseDecision::Close,
                    1 => CloseDecision::KeepOpen,
                    2 => CloseDecision::Pending,
                    _ => return Err(DecodeError::Value),
                };
                Ok(Self {
                    generation,
                    event: ClientEvent::CloseAnswer {
                        serial: nonzero(serial)?,
                        decision,
                    },
                })
            }
            23 => {
                let (prefix, bytes) = packet
                    .payload
                    .split_at_checked(8)
                    .ok_or(DecodeError::Length)?;
                let [generation] = decode_words(prefix)?;
                let text = core::str::from_utf8(bytes).map_err(|_| DecodeError::Value)?;
                Ok(Self {
                    generation,
                    event: ClientEvent::SetTitle(Title::new(text)?),
                })
            }
            6 => {
                let [
                    generation,
                    frame,
                    buffer,
                    configure_serial,
                    position,
                    size,
                    padding,
                ] = decode_words(packet.payload)?;
                let (x, y) = split(position);
                let (width, height) = split(size);
                let damage = Damage {
                    x,
                    y,
                    width,
                    height,
                };
                if padding != 0 || !damage.valid_for_submit(configure_serial) {
                    return Err(DecodeError::Value);
                }
                Ok(Self {
                    generation,
                    event: ClientEvent::Submit {
                        frame: nonzero(frame)?,
                        buffer: nonzero(buffer)?,
                        configure_serial,
                        damage,
                    },
                })
            }
            _ => Err(DecodeError::Operation),
        }
    }

    pub fn write_ipc(self, message: &mut libtoren::Message<'_>) -> Result<(), DecodeError> {
        write_ipc(message, |out| self.encode(out))
    }

    /// Encode a pick request with its texts (ops 35-38).
    pub fn encode_pick(
        output: &mut [u8],
        generation: u64,
        request: PickRequest,
        texts: &PickTexts<'_>,
    ) -> Result<usize, DecodeError> {
        pick::encode_request(output, generation, request, texts)
    }

    pub fn write_pick(
        message: &mut libtoren::Message<'_>,
        generation: u64,
        request: PickRequest,
        texts: &PickTexts<'_>,
    ) -> Result<(), DecodeError> {
        write_ipc(message, |out| {
            Self::encode_pick(out, generation, request, texts)
        })
    }

    /// Whether the request carries exactly one capability, in IPC attachment
    /// slot zero: a buffer's memory object or the notification to raise.
    fn carries_capability(self) -> bool {
        matches!(
            self.event,
            ClientEvent::RegisterBuffer { .. } | ClientEvent::SelectWake { .. }
        )
    }

    /// Write a request that carries a capability: `RegisterBuffer` with its
    /// memory object, or `SelectWake` with its notification.
    pub fn write_registration(
        self,
        message: &mut libtoren::Message<'_>,
        capability: libtoren::Handle,
    ) -> Result<(), DecodeError> {
        if !self.carries_capability() || message.caps().next().is_some() {
            return Err(DecodeError::Value);
        }
        self.write_ipc(message)?;
        message.push_cap(capability).map_err(|_| DecodeError::Value)
    }

    /// Decode a client request and require exactly one attachment on RegisterBuffer and
    /// SelectWake only. The receiver must validate the capability's kind and rights before use.
    pub fn read_with_attachment(
        message: &libtoren::Message<'_>,
    ) -> Result<(Self, Option<libtoren::Handle>), DecodeError> {
        let request = Self::decode(message.bytes())?;
        let mut caps = message.caps();
        let capability = caps.next();
        if capability.is_some() != request.carries_capability() || caps.next().is_some() {
            return Err(DecodeError::Value);
        }
        Ok((request, capability))
    }

    pub fn read_ipc(message: &libtoren::Message<'_>) -> Result<Self, DecodeError> {
        Self::decode(ipc_bytes(message)?)
    }
}

impl CompositorMessage {
    pub fn encode(self, output: &mut [u8]) -> Result<usize, DecodeError> {
        let g = self.generation;
        match self.event {
            CompositorEvent::Connected => encode_words(output, 2, &[g]),
            CompositorEvent::TitleSet => encode_words(output, 24, &[g]),
            CompositorEvent::SurfaceClosed => encode_words(output, 22, &[g]),
            CompositorEvent::Configure {
                width,
                height,
                serial,
                state,
                scale,
            } if width != 0 && height != 0 && valid_scale(scale) => encode_words(
                output,
                3,
                &[
                    g,
                    pair(width, height),
                    serial,
                    state as u64 | u64::from(scale) << 8,
                ],
            ),
            CompositorEvent::CloseRequested { serial } => {
                encode_words(output, 20, &[g, nonzero(serial)?, 0])
            }
            CompositorEvent::DrawNext => encode_words(output, 4, &[g]),
            CompositorEvent::Hidden => encode_words(output, 5, &[g]),
            CompositorEvent::Presented {
                frame,
                monotonic_ns,
            } => encode_words(output, 7, &[g, nonzero(frame)?, monotonic_ns]),
            CompositorEvent::Discarded { frame } => encode_words(output, 8, &[g, nonzero(frame)?]),
            CompositorEvent::Released { frame } => encode_words(output, 9, &[g, nonzero(frame)?]),
            CompositorEvent::KeyInput { code, pressed } if valid_key(code, pressed) => {
                encode_words(output, 26, &[g, u64::from(code), u64::from(pressed)])
            }
            CompositorEvent::PointerSelected => encode_words(output, 30, &[g]),
            CompositorEvent::WakeSelected => encode_words(output, 46, &[g]),
            CompositorEvent::Activity { focused, minimized } if !(focused && minimized) => {
                encode_words(output, 43, &[g, u64::from(focused), u64::from(minimized)])
            }
            CompositorEvent::Page(page) => {
                let [low, high] = page.words();
                encode_words(output, 50, &[g, low, high])
            }
            CompositorEvent::Screen { width, height } if width != 0 && height != 0 => {
                encode_words(output, 54, &[g, pair(width, height)])
            }
            CompositorEvent::SizeRequested => encode_words(output, 33, &[g]),
            CompositorEvent::StateRequested => encode_words(output, 34, &[g]),
            CompositorEvent::PickStarted { serial } => {
                encode_words(output, 39, &[g, nonzero(serial)?])
            }
            CompositorEvent::PickEnded { serial, reason } => {
                encode_words(output, 41, &[g, nonzero(serial)?, reason as u64])
            }
            CompositorEvent::Pointer { x, y, event } => {
                let (kind, argument) = pointer_words(x, y, event)?;
                encode_words(
                    output,
                    29,
                    &[g, pair(x as u32, y as u32), pair(kind, argument)],
                )
            }
            CompositorEvent::Input(key) => encode_words(output, 10, &[g, key as u64]),
            CompositorEvent::ClientBudgetAvailable => encode_words(output, 13, &[g]),
            CompositorEvent::BufferRegistered { buffer } => {
                encode_words(output, 17, &[g, nonzero(buffer)?])
            }
            CompositorEvent::Output {
                index,
                output: descriptor,
            } => {
                let (id, position, size) = match descriptor {
                    Some(d) if d.id != 0 && d.width != 0 && d.height != 0 => {
                        (d.id, pair(d.x as u32, d.y as u32), pair(d.width, d.height))
                    }
                    Some(_) => return Err(DecodeError::Value),
                    None => (0, 0, 0),
                };
                encode_words(output, 19, &[g, u64::from(index), id, position, size])
            }
            CompositorEvent::Rejected(reason) => encode_words(output, 15, &[g, reason as u64]),
            _ => Err(DecodeError::Value),
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let packet = decode_packet(bytes)?;
        let (generation, event) = match packet.op {
            2 | 4 | 5 | 13 | 22 | 24 | 30 | 33 | 34 | 46 => {
                let [g] = decode_words(packet.payload)?;
                let event = match packet.op {
                    2 => CompositorEvent::Connected,
                    30 => CompositorEvent::PointerSelected,
                    46 => CompositorEvent::WakeSelected,
                    33 => CompositorEvent::SizeRequested,
                    34 => CompositorEvent::StateRequested,
                    4 => CompositorEvent::DrawNext,
                    5 => CompositorEvent::Hidden,
                    22 => CompositorEvent::SurfaceClosed,
                    24 => CompositorEvent::TitleSet,
                    _ => CompositorEvent::ClientBudgetAvailable,
                };
                (g, event)
            }
            3 => {
                let [g, size, serial, state] = decode_words(packet.payload)?;
                let (width, height) = split(size);
                if width == 0 || height == 0 {
                    return Err(DecodeError::Value);
                }
                let scale = u16::try_from(state >> 8)
                    .ok()
                    .filter(|scale| valid_scale(*scale))
                    .ok_or(DecodeError::Value)?;
                let state = window_state(state & 0xff)?;
                (
                    g,
                    CompositorEvent::Configure {
                        width,
                        height,
                        serial,
                        state,
                        scale,
                    },
                )
            }
            43 => {
                let [g, focused, minimized] = decode_words(packet.payload)?;
                if focused > 1 || minimized > 1 || focused + minimized > 1 {
                    return Err(DecodeError::Value);
                }
                (
                    g,
                    CompositorEvent::Activity {
                        focused: focused == 1,
                        minimized: minimized == 1,
                    },
                )
            }
            50 => {
                let [g, low, high] = decode_words(packet.payload)?;
                (g, CompositorEvent::Page(Page::from_words([low, high])?))
            }
            54 => {
                let [g, size] = decode_words(packet.payload)?;
                let (width, height) = split(size);
                if width == 0 || height == 0 {
                    return Err(DecodeError::Value);
                }
                (g, CompositorEvent::Screen { width, height })
            }
            26 => {
                let [g, code, pressed] = decode_words(packet.payload)?;
                let code = u16::try_from(code).map_err(|_| DecodeError::Value)?;
                if pressed > 1 || !valid_key(code, pressed == 1) {
                    return Err(DecodeError::Value);
                }
                (
                    g,
                    CompositorEvent::KeyInput {
                        code,
                        pressed: pressed == 1,
                    },
                )
            }
            29 => {
                let [g, position, words] = decode_words(packet.payload)?;
                let (x, y) = split(position);
                let (x, y) = (x as i32, y as i32);
                let (kind, argument) = split(words);
                let button = |argument| match argument {
                    0 => Ok(PointerButton::Left),
                    1 => Ok(PointerButton::Right),
                    2 => Ok(PointerButton::Middle),
                    _ => Err(DecodeError::Value),
                };
                let event = match kind {
                    1 => PointerEvent::Motion,
                    2 => PointerEvent::Press(button(argument)?),
                    3 => PointerEvent::Release(button(argument)?),
                    4 => PointerEvent::Wheel(argument as i32),
                    5 => PointerEvent::Leave,
                    _ => return Err(DecodeError::Value),
                };
                // Reject what the encoder never produces, so each event has
                // exactly one encoding.
                if pointer_words(x, y, event)? != (kind, argument) {
                    return Err(DecodeError::Value);
                }
                (g, CompositorEvent::Pointer { x, y, event })
            }
            20 => {
                let [g, serial, reserved] = decode_words(packet.payload)?;
                if reserved != 0 {
                    return Err(DecodeError::Value);
                }
                (
                    g,
                    CompositorEvent::CloseRequested {
                        serial: nonzero(serial)?,
                    },
                )
            }
            7 => {
                let [g, frame, monotonic_ns] = decode_words(packet.payload)?;
                (
                    g,
                    CompositorEvent::Presented {
                        frame: nonzero(frame)?,
                        monotonic_ns,
                    },
                )
            }
            8 | 9 => {
                let [g, frame] = decode_words(packet.payload)?;
                let frame = nonzero(frame)?;
                let event = if packet.op == 8 {
                    CompositorEvent::Discarded { frame }
                } else {
                    CompositorEvent::Released { frame }
                };
                (g, event)
            }
            10 => {
                let [g, key] = decode_words(packet.payload)?;
                let key = match key {
                    1 => Key::Tab,
                    2 => Key::ShiftTab,
                    3 => Key::Enter,
                    4 => Key::Space,
                    _ => return Err(DecodeError::Value),
                };
                (g, CompositorEvent::Input(key))
            }
            39 => {
                let [g, serial] = decode_words(packet.payload)?;
                (
                    g,
                    CompositorEvent::PickStarted {
                        serial: nonzero(serial)?,
                    },
                )
            }
            40 => {
                let (g, serial, kind, _) = pick::decode_chosen(packet.payload)?;
                (g, CompositorEvent::FileChosen { serial, kind })
            }
            41 => {
                let [g, serial, reason] = decode_words(packet.payload)?;
                (
                    g,
                    CompositorEvent::PickEnded {
                        serial: nonzero(serial)?,
                        reason: PickEnd::from_word(reason)?,
                    },
                )
            }
            17 => {
                let [g, buffer] = decode_words(packet.payload)?;
                (
                    g,
                    CompositorEvent::BufferRegistered {
                        buffer: nonzero(buffer)?,
                    },
                )
            }
            19 => {
                let [g, index, id, position, size] = decode_words(packet.payload)?;
                let index = u32::try_from(index).map_err(|_| DecodeError::Value)?;
                let (width, height) = split(size);
                let output = match id {
                    0 if position == 0 && size == 0 => None,
                    0 => return Err(DecodeError::Value),
                    _ if width != 0 && height != 0 => {
                        let (x, y) = split(position);
                        Some(Output {
                            id,
                            x: x as i32,
                            y: y as i32,
                            width,
                            height,
                        })
                    }
                    _ => return Err(DecodeError::Value),
                };
                (g, CompositorEvent::Output { index, output })
            }
            15 => {
                let [g, reason] = decode_words(packet.payload)?;
                let reason = match reason {
                    1 => Rejection::Malformed,
                    2 => Rejection::Session,
                    3 => Rejection::NoEvent,
                    4 => Rejection::PixelTransportUnavailable,
                    5 => Rejection::BufferBudget,
                    6 => Rejection::UnknownBuffer,
                    7 => Rejection::ResizeDeferred,
                    8 => Rejection::NotAllowed,
                    9 => Rejection::PickerBusy,
                    10 => Rejection::Unavailable,
                    11 => Rejection::NoApp,
                    _ => return Err(DecodeError::Value),
                };
                (g, CompositorEvent::Rejected(reason))
            }
            _ => return Err(DecodeError::Operation),
        };
        Ok(Self { generation, event })
    }

    /// Every event but `FileChosen`, which needs its capability
    /// ([`Self::write_with_handle`]).
    pub fn write_ipc(self, message: &mut libtoren::Message<'_>) -> Result<(), DecodeError> {
        if matches!(self.event, CompositorEvent::FileChosen { .. }) {
            return Err(DecodeError::Value);
        }
        write_ipc(message, |out| self.encode(out))
    }

    /// Encode `FileChosen` with its display name (a valid name, see
    /// [`pick::valid_name`]). `encode` refuses it without the name.
    pub fn encode_chosen(self, output: &mut [u8], name: &str) -> Result<usize, DecodeError> {
        match self.event {
            CompositorEvent::FileChosen { serial, kind } => {
                pick::encode_chosen(output, self.generation, serial, kind, name)
            }
            _ => Err(DecodeError::Value),
        }
    }

    /// `FileChosen` with its name and the chosen object's capability in
    /// IPC attachment slot zero.
    pub fn write_with_handle(
        self,
        message: &mut libtoren::Message<'_>,
        name: &str,
        handle: libtoren::Handle,
    ) -> Result<(), DecodeError> {
        write_ipc(message, |out| self.encode_chosen(out, name))?;
        message.push_cap(handle).map_err(|_| DecodeError::Value)
    }

    /// Every event but `FileChosen`; a message with a capability is
    /// rejected.
    pub fn read_ipc(message: &libtoren::Message<'_>) -> Result<Self, DecodeError> {
        let event = Self::decode(ipc_bytes(message)?)?;
        if matches!(event.event, CompositorEvent::FileChosen { .. }) {
            return Err(DecodeError::Value);
        }
        Ok(event)
    }

    /// Decode an event and require exactly one attachment on `FileChosen`
    /// only. The receiver owns the capability from then on.
    pub fn read_with_attachment(
        message: &libtoren::Message<'_>,
    ) -> Result<(Self, Option<libtoren::Handle>), DecodeError> {
        let event = Self::decode(message.bytes())?;
        let mut caps = message.caps();
        let handle = caps.next();
        if handle.is_some() != matches!(event.event, CompositorEvent::FileChosen { .. })
            || caps.next().is_some()
        {
            return Err(DecodeError::Value);
        }
        Ok((event, handle))
    }
}

fn ipc_bytes<'a>(message: &'a libtoren::Message<'_>) -> Result<&'a [u8], DecodeError> {
    if message.caps().next().is_some() {
        return Err(DecodeError::Value);
    }
    Ok(message.bytes())
}

fn write_ipc(
    message: &mut libtoren::Message<'_>,
    encode: impl FnOnce(&mut [u8]) -> Result<usize, DecodeError>,
) -> Result<(), DecodeError> {
    ipc_bytes(message)?;
    let length = encode(message.buffer_mut())?;
    message.set_len(length).map_err(|_| DecodeError::Length)
}

fn encode_words(output: &mut [u8], op: u32, words: &[u64]) -> Result<usize, DecodeError> {
    let len = header(output, PROTOCOL, VERSION, op, 0, words.len() * 8)?;
    for (out, word) in output[HEADER_SIZE..len]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip(words)
    {
        *out = word.to_le_bytes();
    }
    Ok(len)
}

/// The kind and argument words of a pointer event. Motion and Leave carry
/// no argument, Leave also no position, and a wheel step is never zero.
fn pointer_words(x: i32, y: i32, event: PointerEvent) -> Result<(u32, u32), DecodeError> {
    Ok(match event {
        PointerEvent::Motion => (1, 0),
        PointerEvent::Press(button) => (2, button as u32),
        PointerEvent::Release(button) => (3, button as u32),
        PointerEvent::Wheel(0) => return Err(DecodeError::Value),
        PointerEvent::Wheel(steps) => (4, steps as u32),
        PointerEvent::Leave if x == 0 && y == 0 => (5, 0),
        PointerEvent::Leave => return Err(DecodeError::Value),
    })
}

/// Output scales in percent a Configure may carry.
pub const fn valid_scale(scale: u16) -> bool {
    matches!(scale, 100..=400)
}

fn window_state(word: u64) -> Result<WindowState, DecodeError> {
    Ok(match word {
        0 => WindowState::Normal,
        1 => WindowState::Maximized,
        2 => WindowState::Fullscreen,
        3 => WindowState::Tiled,
        4 => WindowState::Desktop,
        _ => return Err(DecodeError::Value),
    })
}

/// Tiling is the compositor's layout, and the desktop is the compositor's choice; an app can ask only for the others.
fn requestable(state: WindowState) -> bool {
    !matches!(state, WindowState::Tiled | WindowState::Desktop)
}

fn valid_key(code: u16, pressed: bool) -> bool {
    (code == 0 && !pressed) || (code & !0x17f == 0 && code & 0x7f != 0)
}

fn decode_packet(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL {
        return Err(DecodeError::Protocol);
    }
    if packet.version != VERSION {
        return Err(DecodeError::Version);
    }
    if packet.flags != 0 {
        return Err(DecodeError::Flags);
    }
    Ok(packet)
}

fn decode_words<const N: usize>(payload: &[u8]) -> Result<[u64; N], DecodeError> {
    let (words, rest) = payload.as_chunks::<8>();
    let exact: &[[u8; 8]; N] = words.try_into().map_err(|_| DecodeError::Length)?;
    if !rest.is_empty() {
        return Err(DecodeError::Length);
    }
    Ok(exact.map(u64::from_le_bytes))
}

fn pair(lo: u32, hi: u32) -> u64 {
    u64::from(lo) | (u64::from(hi) << 32)
}
fn split(word: u64) -> (u32, u32) {
    (word as u32, (word >> 32) as u32)
}
fn nonzero(value: u64) -> Result<u64, DecodeError> {
    if value == 0 {
        Err(DecodeError::Value)
    } else {
        Ok(value)
    }
}

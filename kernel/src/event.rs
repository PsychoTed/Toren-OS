//! Strukturerade händelser (ADR-0006, docs/ABI.md).
//!
//! Kärnan beskriver vad som hänt med ett stabilt händelse-ID och namngivna
//! fält, inte med en färdig mening: `MEMORY_ALLOCATION_FAILED requested=4096`.
//! Text för människor görs först vid visning (`log`), på användarens språk.
//! Skript läser `log --json` och behöver aldrig tolka översatt text.
//!
//! Regler (samma som för felkoder i ABI.md):
//! - Ett ID:s nummer och namn ändras aldrig. Nya läggs till i slutet.
//!   Nummer återanvänds aldrig, inte ens för borttagna händelser.
//! - Samma sak gäller fältnycklarna (`Key`).
//! - Händelser och nycklar översätts aldrig, bara beskrivningen i `log`.
//!
//! Loggen är en ringbuffert i kärnan med de senaste `CAPACITY` händelserna.
//! Den är statisk (inte på heapen) så att den fungerar även vid tidiga fel och
//! i undantagshanteraren. När loggtjänsten finns (0.5) läser den härifrån.

use crate::i18n::Msg;
use crate::sync::Mutex;
use core::sync::atomic::{AtomicU64, Ordering};

macro_rules! stable_ids {
    ($(#[$m:meta])* $vis:vis enum $name:ident: $repr:ty { $($variant:ident = $num:literal, $code:literal;)* }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr($repr)]
        $vis enum $name { $($variant = $num),* }

        impl $name {
            #[allow(dead_code)]
            pub const ALL: &[$name] = &[$($name::$variant),*];

            pub fn code(self) -> &'static str {
                match self { $($name::$variant => $code),* }
            }

            #[allow(dead_code)]
            pub fn number(self) -> $repr {
                self as $repr
            }
        }
    };
}

stable_ids! {
    /// Händelse-ID. Stabila nummer och namn.
    pub enum EventId: u32 {
        BootComplete = 1, "BOOT_COMPLETE";
        CpuException = 2, "CPU_EXCEPTION";
        KernelPanic = 3, "KERNEL_PANIC";
        MemoryAllocationFailed = 4, "MEMORY_ALLOCATION_FAILED";
        SelftestFinished = 5, "SELFTEST_FINISHED";
        WxAuditFailed = 6, "WX_AUDIT_FAILED";
        SettingChanged = 7, "SETTING_CHANGED";
        MemoryReclaimed = 8, "MEMORY_RECLAIMED";
        SmpStarted = 9, "SMP_STARTED";
        UserFault = 10, "USER_FAULT";
        MemoryRevoked = 11, "MEMORY_REVOKED";
    }
}

stable_ids! {
    /// Fältnycklar. Stabila nummer och namn.
    pub enum Key: u16 {
        Version = 1, "version";
        MemFreeKib = 2, "mem_free_kib";
        // Reserverad: uppstartstid när tidmätning före timern finns (TSC).
        BootMs = 3, "boot_ms";
        Vector = 4, "vector";
        Rip = 5, "rip";
        Address = 6, "address";
        Reason = 7, "reason";
        Requested = 8, "requested";
        Available = 9, "available";
        Passed = 10, "passed";
        Total = 11, "total";
        Violations = 12, "violations";
        Setting = 13, "setting";
        Value = 14, "value";
        File = 15, "file";
        Line = 16, "line";
        ReclaimedKib = 17, "reclaimed_kib";
        Cpus = 18, "cpus";
        Expected = 19, "expected";
        Pid = 20, "pid";
        Object = 21, "object";
        Pages = 22, "pages";
    }
}

stable_ids! {
    /// Allvarlighetsgrad (ABI.md).
    pub enum Severity: u16 {
        Debug = 0, "debug";
        Info = 1, "info";
        Warning = 2, "warning";
        Error = 3, "error";
        Fatal = 4, "fatal";
    }
}

impl EventId {
    /// Beskrivning för människor, på användarens språk.
    pub fn text(self) -> Msg {
        match self {
            EventId::BootComplete => Msg::EvBootComplete,
            EventId::CpuException => Msg::EvCpuException,
            EventId::KernelPanic => Msg::EvKernelPanic,
            EventId::MemoryAllocationFailed => Msg::EvMemoryAllocationFailed,
            EventId::SelftestFinished => Msg::EvSelftestFinished,
            EventId::WxAuditFailed => Msg::EvWxAuditFailed,
            EventId::SettingChanged => Msg::EvSettingChanged,
            EventId::MemoryReclaimed => Msg::EvMemoryReclaimed,
            EventId::SmpStarted => Msg::EvSmpStarted,
            EventId::UserFault => Msg::EvUserFault,
            EventId::MemoryRevoked => Msg::EvMemoryRevoked,
        }
    }
}

/// Kort text inbäddad i händelsen (ingen heap). Längre text kortas.
#[derive(Clone, Copy)]
pub struct Text {
    buf: [u8; 22],
    len: u8,
}

impl Text {
    pub fn new(s: &str) -> Text {
        let mut end = s.len().min(22);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        let mut buf = [0; 22];
        buf[..end].copy_from_slice(&s.as_bytes()[..end]);
        Text { buf, len: end as u8 }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

#[derive(Clone, Copy)]
pub enum Value {
    U64(u64),
    /// Adress: visas i hex, och som sträng i JSON.
    Addr(u64),
    Text(Text),
}

impl From<u64> for Value {
    fn from(v: u64) -> Value {
        Value::U64(v)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Text(Text::new(s))
    }
}

pub const MAX_FIELDS: usize = 4;

#[derive(Clone, Copy)]
pub struct Event {
    pub id: EventId,
    pub severity: Severity,
    /// Millisekunder sedan start (0 innan timern startat).
    pub time_ms: u64,
    /// Processen som orsakade händelsen. 0 = kärnan själv (inga processer än).
    pub pid: u32,
    fields: [(Key, Value); MAX_FIELDS],
    count: u8,
}

impl Event {
    pub fn new(id: EventId, severity: Severity) -> Event {
        Event { id, severity, time_ms: crate::time::uptime_ms(), pid: 0, fields: [(Key::Value, Value::U64(0)); MAX_FIELDS], count: 0 }
    }

    /// Lägg till ett fält. Fält utöver `MAX_FIELDS` ignoreras (fel i koden,
    /// upptäcks av att fältet saknas i loggen, inte av en krasch).
    pub fn with(mut self, key: Key, value: impl Into<Value>) -> Event {
        if (self.count as usize) < MAX_FIELDS {
            self.fields[self.count as usize] = (key, value.into());
            self.count += 1;
        }
        self
    }

    pub fn addr(self, key: Key, value: u64) -> Event {
        self.with(key, Value::Addr(value))
    }

    pub fn fields(&self) -> &[(Key, Value)] {
        &self.fields[..self.count as usize]
    }

    pub fn emit(self) {
        emit(self)
    }
}

pub const CAPACITY: usize = 32;

struct Log {
    events: [Option<Event>; CAPACITY],
    /// Totalt antal händelser hittills (nästa plats = next % CAPACITY).
    next: u64,
}

static LOG: Mutex<Log> = Mutex::new(Log { events: [None; CAPACITY], next: 0 });
/// Händelser som inte kom in i loggen för att låset var upptaget (t.ex. ett
/// fel mitt i en annan händelse). Räknas så att förlusten syns.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Number of events per id since boot: all, and those with severity warning
/// or higher. Unlike the log (the latest `CAPACITY`), nothing is evicted, so
/// test mode can check that no unexpected warnings occurred however many
/// events the self-test produces.
const COUNTED_IDS: usize = 64;
static COUNT_ALL: [AtomicU64; COUNTED_IDS] = [const { AtomicU64::new(0) }; COUNTED_IDS];
static COUNT_SEVERE: [AtomicU64; COUNTED_IDS] = [const { AtomicU64::new(0) }; COUNTED_IDS];

fn counter_index(id: EventId) -> usize {
    (id.number() as usize).min(COUNTED_IDS - 1)
}

/// (all, warning or higher) for `id` since boot.
pub fn count(id: EventId) -> (u64, u64) {
    let i = counter_index(id);
    (COUNT_ALL[i].load(Ordering::Relaxed), COUNT_SEVERE[i].load(Ordering::Relaxed))
}

/// Lägg en händelse i loggen. Väntar aldrig på låset, så det går att anropa
/// från avbrott och undantag.
pub fn emit(ev: Event) {
    let i = counter_index(ev.id);
    COUNT_ALL[i].fetch_add(1, Ordering::Relaxed);
    if ev.severity as u16 >= Severity::Warning as u16 {
        COUNT_SEVERE[i].fetch_add(1, Ordering::Relaxed);
    }
    // Med flera kärnor kan låset vara upptaget en kort stund av en annan
    // kärna: försök ett tag innan händelsen räknas som förlorad. Aldrig
    // obegränsat, eftersom felet kan ha inträffat medan den här kärnan
    // själv höll låset.
    let mut guard = None;
    for _ in 0..10_000 {
        guard = LOG.try_lock();
        if guard.is_some() {
            break;
        }
        core::hint::spin_loop();
    }
    match guard {
        Some(mut log) => {
            let i = (log.next % CAPACITY as u64) as usize;
            log.events[i] = Some(ev);
            log.next += 1;
        }
        None => {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Gå igenom loggen, äldst först. Returnerar (totalt antal, tappade).
pub fn for_each(f: &mut dyn FnMut(&Event)) -> (u64, u64) {
    let log = LOG.lock();
    let start = log.next.saturating_sub(CAPACITY as u64);
    for n in start..log.next {
        if let Some(ev) = &log.events[(n % CAPACITY as u64) as usize] {
            f(ev);
        }
    }
    (log.next, DROPPED.load(Ordering::Relaxed))
}

/// Som `for_each`, men gör ingenting om loggen är låst (för felhanterare).
pub fn for_each_nowait(f: &mut dyn FnMut(&Event)) {
    if let Some(log) = LOG.try_lock() {
        let start = log.next.saturating_sub(CAPACITY as u64);
        for n in start..log.next {
            if let Some(ev) = &log.events[(n % CAPACITY as u64) as usize] {
                f(ev);
            }
        }
    }
}

/// Händelsen som JSON-objekt (samma form i `log --json` och framtida loggtjänst).
pub fn write_json(j: &mut crate::json::Json, ev: &Event) {
    j.begin_obj()
        .field_u64("id", ev.id.number() as u64)
        .field_str("event", ev.id.code())
        .field_str("severity", ev.severity.code())
        .field_u64("time_ms", ev.time_ms)
        .field_u64("pid", ev.pid as u64);
    j.key("fields").begin_obj();
    for (k, v) in ev.fields() {
        j.key(k.code());
        match v {
            Value::U64(n) => j.u64(*n),
            Value::Addr(a) => j.hex(*a),
            Value::Text(t) => j.str(t.as_str()),
        };
    }
    j.end_obj().end_obj();
}

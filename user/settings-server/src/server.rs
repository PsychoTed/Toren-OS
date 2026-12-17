// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::document::{self, MAX_FILE};
use libtoren::{
    Deadline, Endpoint, Error, Message, ReplyToken, clock_get, debug_write,
    startup::Startup,
    wire::{HEADER_SIZE, MAX_MESSAGE},
};
use toren_settings::{BUFFER, Key, MAX_WATCH_NS, Reply, Request, Scope, Status, Value};

#[allow(dead_code)] // Shared file protocol includes operations this client does not use.
#[path = "../../tfs-protocol.rs"]
mod files;

const WATCHERS: usize = 8;
const FILE_DEADLINE_NS: u64 = 4_000_000_000;

struct Path {
    parent: &'static [u8],
    dir: &'static [u8],
    file: &'static [u8],
    temp: &'static [u8],
    bad: &'static [u8],
    invalid: &'static str,
    unavailable: &'static str,
}

const PATHS: [Path; 2] = [
    Path {
        parent: b"/system",
        dir: b"/system/settings",
        file: b"/system/settings/settings.conf",
        temp: b"/system/settings/settings.tmp",
        bad: b"/system/settings/settings.conf.bad",
        invalid: "settings-server: invalid system settings; using defaults\n",
        unavailable: "settings-server: system settings unavailable; using defaults\n",
    },
    Path {
        parent: b"/user",
        dir: b"/user/settings",
        file: b"/user/settings/settings.conf",
        temp: b"/user/settings/settings.tmp",
        bad: b"/user/settings/settings.conf.bad",
        invalid: "settings-server: invalid user settings; using defaults\n",
        unavailable: "settings-server: user settings unavailable; using defaults\n",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspection {
    Unavailable,
    Clean,
    Corrupt,
}

struct Document {
    text: [u8; MAX_FILE],
    len: usize,
    inspection: Inspection,
}

impl Document {
    const fn new() -> Self {
        Self {
            text: [0; MAX_FILE],
            len: 0,
            inspection: Inspection::Unavailable,
        }
    }
}

struct Storage {
    files: [Document; 2],
    staging: [u8; MAX_FILE],
    message: [u8; MAX_MESSAGE],
}

static mut STORAGE: Storage = Storage {
    files: [Document::new(), Document::new()],
    staging: [0; MAX_FILE],
    message: [0; MAX_MESSAGE],
};

struct Watch {
    token: ReplyToken,
    until: u64,
}

pub fn run(start: Startup<'_>) -> u32 {
    let (Some(settings), Some(files)) = (start.capability("settings"), start.capability("files"))
    else {
        return 1;
    };
    let storage = &raw mut STORAGE;
    // SAFETY: This one-thread service owns the buffers for its entire lifetime.
    let storage = unsafe { &mut *storage };
    match serve(Endpoint(settings), Endpoint(files), storage) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn serve(settings: Endpoint, endpoint: Endpoint, store: &mut Storage) -> Result<(), Error> {
    let mut values = document::defaults();
    if cfg!(feature = "test-corrupt") {
        // CI builds a separate test ISO. The fixture is written through the
        // real private file endpoint and survives reboot on the test disk.
        write_document(
            endpoint,
            &mut store.message,
            &PATHS[1],
            b"broken settings\n",
            false,
        )
        .map_err(|_| Error::InvalidArgument)?;
        let _ = debug_write("settings-server: corrupt fixture saved\n");
    }
    for scope in [Scope::System, Scope::User] {
        store.inspect(endpoint, scope, &mut values);
    }

    let mut revision = clock_get()?;
    let mut watchers: [Option<Watch>; WATCHERS] = [const { None }; WATCHERS];
    let _ = debug_write("settings-server: ready\n");
    loop {
        let now = clock_get()?;
        for entry in &mut watchers {
            if entry.as_ref().is_some_and(|watch| watch.until <= now)
                && let Some(watch) = entry.take()
            {
                respond(watch.token, Status::Expired, revision, None);
            }
        }
        let deadline = watchers
            .iter()
            .flatten()
            .map(|watch| watch.until)
            .min()
            .map_or(Deadline::Never, Deadline::At);
        let mut bytes = [0; BUFFER];
        let mut message = Message::new(&mut bytes)?;
        let token = match settings.recv(&mut message, deadline) {
            Ok(token) => token,
            Err(Error::TimedOut) => continue,
            Err(Error::PeerDead) => return Ok(()),
            Err(error) => return Err(error),
        };
        if message.caps().next().is_some() || token.capacity() < BUFFER {
            for handle in message.caps() {
                let _ = handle.close();
            }
            respond(token, Status::Malformed, revision, None);
            continue;
        }
        match Request::decode(message.bytes()) {
            Ok(Request::Get(key)) => {
                respond(token, Status::Ok, revision, Some(values[key as usize]))
            }
            Ok(Request::Set(value)) => {
                let previous = values;
                let scope = value.key().scope();
                let index = scope as usize;
                if store.files[index].inspection == Inspection::Unavailable {
                    store.inspect(endpoint, scope, &mut values);
                }
                let slot = &mut values[value.key() as usize];
                let status = match store.files[index].inspection {
                    Inspection::Unavailable => Status::Storage,
                    Inspection::Clean if *slot == value => Status::Ok,
                    _ => match store.save(endpoint, value) {
                        Ok(()) => {
                            *slot = value;
                            Status::Ok
                        }
                        Err(_) => Status::Storage,
                    },
                };
                if values != previous {
                    revision = clock_get()?.max(revision.saturating_add(1));
                    for entry in &mut watchers {
                        if let Some(watch) = entry.take() {
                            respond(watch.token, Status::Ok, revision, None);
                        }
                    }
                }
                respond(token, status, revision, None);
            }
            Ok(Request::Watch { after, until }) => {
                let now = clock_get()?;
                if until <= now || until - now > MAX_WATCH_NS {
                    respond(token, Status::Expired, revision, None);
                } else if after != revision {
                    respond(token, Status::Ok, revision, None);
                } else if let Some(entry) = watchers.iter_mut().find(|watch| watch.is_none()) {
                    *entry = Some(Watch { token, until });
                } else {
                    respond(token, Status::Busy, revision, None);
                }
            }
            Err(_) => respond(token, Status::Malformed, revision, None),
        }
    }
}

fn respond(mut token: ReplyToken, status: Status, revision: u64, value: Option<Value>) {
    let mut bytes = [0; BUFFER];
    if let Ok(len) = (Reply {
        status,
        revision,
        value,
    })
    .write(&mut bytes)
    {
        let mut message = Message::new(&mut bytes).expect("fixed reply buffer");
        if len <= token.capacity() {
            message.set_len(len).expect("encoded reply fits");
        }
        // A disconnected or timed-out watcher cannot block later requests.
        let _ = token.reply(message);
    }
}

impl Storage {
    fn inspect(&mut self, endpoint: Endpoint, scope: Scope, values: &mut [Value; Key::ALL.len()]) {
        let index = scope as usize;
        let path = &PATHS[index];
        let doc = &mut self.files[index];
        let result = read_document(endpoint, &mut self.message, path.file, &mut doc.text);
        doc.len = 0;
        let (inspection, loaded) = match result {
            Ok(Some(len)) => match document::parse(&doc.text[..len], scope) {
                Some(loaded) => {
                    doc.len = len;
                    (Inspection::Clean, loaded)
                }
                None => (Inspection::Corrupt, document::defaults()),
            },
            Ok(None) => {
                let _ = debug_write(path.unavailable);
                (Inspection::Clean, document::defaults())
            }
            Err(FileError::Corrupt) => (Inspection::Corrupt, document::defaults()),
            Err(_) => (Inspection::Unavailable, document::defaults()),
        };
        doc.inspection = inspection;
        match inspection {
            Inspection::Corrupt => {
                let _ = debug_write(path.invalid);
            }
            Inspection::Unavailable => {
                let _ = debug_write(path.unavailable);
                return;
            }
            Inspection::Clean => {}
        }
        for key in Key::ALL.into_iter().filter(|key| key.scope() == scope) {
            values[key as usize] = loaded[key as usize];
        }
    }

    fn save(&mut self, endpoint: Endpoint, value: Value) -> Result<(), FileError> {
        let index = value.key().scope() as usize;
        let doc = &mut self.files[index];
        let len = document::replace(&doc.text[..doc.len], value, &mut self.staging)
            .ok_or(FileError::Corrupt)?;
        let backup = doc.inspection == Inspection::Corrupt;
        if let Err(error) = write_document(
            endpoint,
            &mut self.message,
            &PATHS[index],
            &self.staging[..len],
            backup,
        ) {
            // A timed-out rename may have committed. Inspect before any retry.
            doc.inspection = Inspection::Unavailable;
            return Err(error);
        }
        doc.inspection = Inspection::Clean;
        doc.text[..len].copy_from_slice(&self.staging[..len]);
        doc.len = len;
        if cfg!(feature = "test-corrupt") && backup && index == Scope::User as usize {
            let length = read_document(
                endpoint,
                &mut self.message,
                PATHS[index].bad,
                &mut self.staging,
            )?;
            if length.map(|len| &self.staging[..len]) != Some(b"broken settings\n") {
                return Err(FileError::Corrupt);
            }
            let _ = debug_write("settings-server: corrupt backup verified\n");
        }
        Ok(())
    }
}

#[derive(Debug)]
enum FileError {
    Code(u32),
    Protocol,
    Corrupt,
}

fn file_deadline() -> Result<Deadline, FileError> {
    Ok(Deadline::At(
        clock_get()
            .map_err(|_| FileError::Protocol)?
            .saturating_add(FILE_DEADLINE_NS)
            .min(u64::MAX - 1),
    ))
}

fn file_call<'a>(
    endpoint: Endpoint,
    buf: &'a mut [u8; MAX_MESSAGE],
    op: u32,
    parts: &[&[u8]],
    deadline: Deadline,
) -> Result<&'a [u8], FileError> {
    let len = parts.iter().map(|part| part.len()).sum();
    let size = files::encode(buf, op, len).map_err(|_| FileError::Protocol)?;
    let mut offset = HEADER_SIZE;
    for part in parts {
        buf[offset..offset + part.len()].copy_from_slice(part);
        offset += part.len();
    }
    let mut msg = Message::new(buf).map_err(|_| FileError::Protocol)?;
    msg.set_len(size).map_err(|_| FileError::Protocol)?;
    endpoint
        .call(&mut msg, deadline)
        .map_err(|_| FileError::Protocol)?;
    if msg.caps().next().is_some() {
        for handle in msg.caps() {
            let _ = handle.close();
        }
        return Err(FileError::Protocol);
    }
    let len = msg.bytes().len();
    let reply = files::decode(&buf[..len]).map_err(|_| FileError::Protocol)?;
    match reply.op {
        files::FAILURE => {
            let code = reply.payload.try_into().map_err(|_| FileError::Protocol)?;
            Err(FileError::Code(u32::from_le_bytes(code)))
        }
        returned if returned == op => Ok(reply.payload),
        _ => Err(FileError::Protocol),
    }
}

fn read_document(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    path: &[u8],
    output: &mut [u8],
) -> Result<Option<usize>, FileError> {
    let deadline = file_deadline()?;
    let mut offset = 0usize;
    let mut length = None;
    loop {
        let payload = match file_call(
            endpoint,
            buf,
            files::READ,
            &[&(offset as u64).to_le_bytes(), path],
            deadline,
        ) {
            Err(FileError::Code(files::ERR_NOT_FOUND)) if offset == 0 => return Ok(None),
            result => result?,
        };
        let (size, bytes) = payload.split_at_checked(8).ok_or(FileError::Protocol)?;
        let size = u64::from_le_bytes(size.try_into().unwrap());
        if size > output.len() as u64 {
            return Err(FileError::Corrupt);
        }
        let size = size as usize;
        let end = offset.checked_add(bytes.len()).ok_or(FileError::Protocol)?;
        if length.is_some_and(|length| length != size)
            || end > size
            || (end < size && bytes.is_empty())
        {
            return Err(FileError::Protocol);
        }
        output[offset..end].copy_from_slice(bytes);
        if end == size {
            return Ok(Some(size));
        }
        offset = end;
        length = Some(size);
    }
}

fn write_document(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    path: &Path,
    bytes: &[u8],
    backup: bool,
) -> Result<(), FileError> {
    let deadline = file_deadline()?;
    for directory in [path.parent, path.dir] {
        match file_call(endpoint, buf, files::MKDIR, &[directory], deadline) {
            Ok([]) | Err(FileError::Code(files::ERR_EXISTS)) => {}
            Ok(_) => return Err(FileError::Protocol),
            Err(error) => return Err(error),
        }
    }
    let temp_len = (path.temp.len() as u16).to_le_bytes();
    let chunk = MAX_MESSAGE - HEADER_SIZE - 10 - path.temp.len();
    for (i, data) in bytes.chunks(chunk).enumerate() {
        let offset = ((i * chunk) as u64).to_le_bytes();
        if !file_call(
            endpoint,
            buf,
            files::WRITE,
            &[&offset, &temp_len, path.temp, data],
            deadline,
        )?
        .is_empty()
        {
            return Err(FileError::Protocol);
        }
    }
    if backup {
        rename_document(endpoint, buf, path.file, path.bad, deadline)?;
    }
    rename_document(endpoint, buf, path.temp, path.file, deadline)
}

fn rename_document(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    from: &[u8],
    to: &[u8],
    deadline: Deadline,
) -> Result<(), FileError> {
    let from_len = (from.len() as u16).to_le_bytes();
    if file_call(
        endpoint,
        buf,
        files::RENAME,
        &[&from_len, from, to],
        deadline,
    )?
    .is_empty()
    {
        Ok(())
    } else {
        Err(FileError::Protocol)
    }
}

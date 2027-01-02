// SPDX-License-Identifier: MIT OR Apache-2.0
//! The TFS file service protocol (protocol 3, version 3), shared by `tfs-server`, `tfs-client`
//! and `toren-fs`. Ops 1-9 are path based and stateless: every request names an absolute path.
//! Ops 10-12 (`GRANT`, `REVOKE`, `REVOKE_APP`) come only through the `tfs-powerbox` endpoint
//! without a badge; ops 19-32 only through a capability that `GRANT`, `OPEN` or `CREATE`
//! minted (a badged sender on `tfs-powerbox`, ADR-0037): they name no path, the badge selects
//! one file or folder. Op 14 (`TREE`) mints a capability of another kind, for the ops 40-65 only: they
//! name objects by number inside one folder. See user/README.md, "TFS file service".

use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 3;
pub const VERSION: u16 = 3;

/// `u32 start` + path. Reply: `u32 total`, then entries from `start` while they fit:
/// `u8 kind`, `u8 name_len`, `u64 size`, name.
pub const LIST: u32 = 1;
/// `u64 offset` + path. Reply: `u64 file_size`, then file bytes from `offset` while they fit.
pub const READ: u32 = 2;
/// `u64 offset`, `u16 path_len`, path, data. Offset 0 creates the file if needed and
/// truncates it first. Reply: empty.
pub const WRITE: u32 = 3;
/// Path. Reply: empty.
pub const MKDIR: u32 = 4;
/// Path of a file or an empty directory. Reply: empty.
pub const REMOVE: u32 = 5;
/// `u32 from`: the disk behind the server and its partitions, for `lsblk`. Reply: the disk
/// driver's `DESCRIBE` reply, unchanged (`../block-protocol.rs`). `ERR_NO_DISK` without a disk.
pub const DISKS: u32 = 6;
/// `u16 from_len`, from path, to path: move or rename `from` to `to` in one transaction. An
/// existing file at `to` is replaced atomically (write a temporary file, then rename it over the
/// real one); an existing directory at `to` only if both are directories and it is empty.
/// Reply: empty.
pub const RENAME: u32 = 7;
/// Only on the `tfs-unlock` endpoint: `u8 kind` ([`SECRET_RECOVERY`] with the 32-byte key, or
/// [`SECRET_PASSWORD`] with the password's bytes), then the secret. Mounts the encrypted pool
/// the server found locked. Reply: empty. `ERR_WRONG_SECRET`, `ERR_UNLOCK_COST`, or
/// `ERR_NOT_LOCKED` when there is nothing to unlock.
pub const UNLOCK: u32 = 8;
/// Only on the `tfs-unlock` endpoint: empty. Reply: `u8` pool state (`STATE_*`), `u32` the
/// Argon2id memory budget in KiB (0: a password slot cannot be opened on this computer).
/// Also on `tfs-secrets`, where the reply is the state alone.
pub const POOL_STATE: u32 = 9;
/// Only unbadged on `tfs-powerbox`: `u8 rights` (`RIGHT_*`), `u64 app`, path of a file or
/// folder. Reply: `u64 badge`, `u8 kind`, `u64 object` (its TFS object number, never reused),
/// `u64 parent` (the object number of the folder it is in; the root's is its own), the name,
/// and one capability (attached): a send capability on `tfs-powerbox` carrying `badge`, for
/// the object ops below. The settings directories and the powerbox's private directory are
/// refused as for `tfs`. `app` is the powerbox's name for the app the grant is for
/// (`REVOKE_APP`); the server only stores it.
pub const GRANT: u32 = 10;
/// Only unbadged on `tfs-powerbox`: `u64 badge`. Removes that grant and everything opened or
/// created through it (version 3; version 2 left those): every later call through any of them
/// fails with `ERR_REVOKED`. Reply: empty. `ERR_NOT_FOUND` if
/// there is no such grant.
pub const REVOKE: u32 = 11;
/// Only unbadged on `tfs-powerbox`: `u64 app`. Removes every grant of `app`, including the ones
/// opened or created through them. Reply: `u32` grants removed.
pub const REVOKE_APP: u32 = 12;
/// Only unbadged on `tfs-powerbox`: `u8 rights`, `u64 app`, `u64 object`, `u64 parent`, as a
/// `GRANT` reply gave them: grant that object again (a grant the user made permanent, ADR-0037
/// section 4), wherever it was renamed to inside `parent`. Reply as `GRANT`, with the name it
/// has now. `ERR_NOT_FOUND` once it was removed or moved to another folder; `ERR_DENIED` if
/// `parent` lies in a protected directory.
pub const GRANT_OBJECT: u32 = 13;
/// Only on `tfs`: path of a folder. Reply: `u64 node` of that folder, and one capability
/// (attached) for the tree ops below, which reach everything in the folder and nothing else.
/// Refused for a folder with a protected directory in it, so also for `/`.
/// `ERR_GRANTS_FULL` when the server serves too many trees, and `ERR_BUSY` for `/apps` while another client has it.
pub const TREE: u32 = 14;
/// As `TREE`, but the client changes nothing: tree ops that would get `ERR_DENIED`. For programs and what they share
/// (ADR-0065).
pub const TREE_TO_READ: u32 = 70;
/// `u8` length and the path of the own folder of the app that gets the tree, `u8` 1 if it is only to be read, else 0, and the path: as `TREE`
/// or `TREE_TO_READ`. What the app reads stays in memory when it ends, until somebody else needs the memory, and the next tree for it gets
/// that from there. Two apps never have the same own folder, or one could find out what the other reads (ADR-0066).
pub const TREE_FOR_APP: u32 = 82;
/// 16 bytes, chosen at random by the client, and `u8` 1 if the tree is only to be read, else 0: as `TREE`, for the user's home. The settings, the apps' own folders and the trash
/// are not in it, and nothing can get their names there. It is closed at first: until `OPEN_HOME` every request but
/// `TREE_RELEASE` gets `ERR_DENIED`. `ERR_EXISTS`: another tree has that key.
pub const TREE_OF_HOME: u32 = 71;
/// The 16 bytes from `TREE_OF_HOME`, and `u8` 1 to open that tree or 0 to close it. What its client holds stays held for when it is
/// opened again, but the memory of the files that it has mapped is taken away. Reply: empty. `ERR_NOT_FOUND`: no tree has the key.
pub const OPEN_HOME: u32 = 72;
/// Ops 15-18: snapshots of the user's own changes to the system (ADR-0064 section 4), never of the
/// user's files. Only unbadged on `tfs-powerbox`.
///
/// Empty. Saves the changes as they are now. The oldest snapshot goes when there would be more than
/// [`MAX_CHANGES_KEPT`]. Reply: `u64`, its number.
pub const CHANGES_SAVE: u32 = 15;
/// Empty. Reply: for each snapshot, the oldest first: `u64` number, `u64` when it was made (ns).
pub const CHANGES_LIST: u32 = 16;
/// `u64` number: the changes are again as they were then. That snapshot and the older ones stay, the
/// newer ones go. Reply: empty. `ERR_NOT_FOUND` if there is no such snapshot.
pub const CHANGES_BACK: u32 = 17;
/// `u64` number: removes the snapshot, and nothing of what it was made of. Reply: empty.
/// `ERR_NOT_FOUND` if there is no such snapshot.
pub const CHANGES_FORGET: u32 = 18;

/// Object op on a file: 16 bytes, the key that `TREE_PICKS` gave a tree. The file appears there. Reply: `u32 number`, and
/// the name that it was granted under: it is `/picked/<number>/<name>`. A program can use it like one of its own files, but only
/// as far as the grant goes: `ERR_DENIED` for changes without `RIGHT_WRITE`, and `ERR_REVOKED` when the grant is gone. It
/// cannot be renamed, removed or linked to from there. `ERR_NOT_FOUND`: no tree has the key.
pub const PICKED_FILE: u32 = 19;

/// Object op: empty. Reply: `u8 kind`, `u8 rights`, `u64 size` (0 for a folder),
/// `u64 modified` (ns), display name (the name it was granted, opened or created under).
pub const STAT: u32 = 20;
/// Object op on a file: `u64 offset`. Reply: `u64 file_size`, then bytes from `offset` while
/// they fit (as `READ`).
pub const READ_AT: u32 = 21;
/// Object op on a folder: `u32 start`. Reply as `LIST`.
pub const LIST_AT: u32 = 22;
/// Object op on a folder: `u8 rights`, relative path below it (names separated by `/`; no
/// `.`, `..`, empty names or leading `/`). Reply: `u8 kind` and a capability for that object,
/// with at most the folder's rights. The settings directories are refused.
pub const OPEN: u32 = 23;
/// Object op on a folder, needs `RIGHT_WRITE`: `u8 kind` (`KIND_FILE` or `KIND_DIR`),
/// `u8 rights`, one name. Creates an empty file or folder there. Reply: a capability for it
/// (no payload).
pub const CREATE: u32 = 24;
/// Object op on a file, needs `RIGHT_WRITE`: `u64 total`, the new contents' size (at most
/// [`MAX_REPLACE`]). Starts a replace; an earlier unfinished one through the same capability
/// is dropped. Reply: empty. `ERR_TOO_LARGE`, or `ERR_BUSY` while other saves hold the
/// server's staging memory.
pub const REPLACE_BEGIN: u32 = 25;
/// Object op: the next bytes of the new contents. Reply: empty.
pub const REPLACE_CHUNK: u32 = 26;
/// Object op: empty. Once exactly `total` bytes arrived, replaces the file's contents in one
/// transaction: a crash leaves the old or the new contents, never a mix. The file keeps its
/// identity, so every grant to it stays valid. Reply: empty. `ERR_REPLACE_STATE` without a
/// begun replace or with the wrong byte count (the replace is dropped either way).
pub const REPLACE_COMMIT: u32 = 27;

/// Ops 28-32: a file manager's work below a folder that was granted whole (ADR-0045). `path` is
/// relative as for `OPEN`. They leave no grant behind, so there is no limit on how much an app
/// does with them. The protected directories and the folder of the apps' private data are left
/// out of lists and refused otherwise.
///
/// `u32 start`, path (empty: the folder itself). Reply: `u32 total`, then entries from `start`
/// while they fit: `u8 kind`, `u8 name_len`, `u64 size`, `u64 modified` (ns), name; sorted by the
/// name's bytes.
pub const LIST_BELOW: u32 = 28;
/// Needs `RIGHT_WRITE`: path of a file, a link or an empty folder. Reply: empty.
pub const REMOVE_BELOW: u32 = 29;
/// Needs `RIGHT_WRITE`: `u16 from_len`, from path, to path. Moves or renames in one transaction and
/// never replaces anything: `ERR_EXISTS` if `to` is there. Reply: empty.
pub const RENAME_BELOW: u32 = 30;
/// Needs `RIGHT_WRITE`: `u64 offset`, `u16 from_len`, from path (a file), to path. Copies the next
/// part (at most [`COPY_STEP`] bytes) in one transaction. Offset 0 creates `to` (`ERR_EXISTS` if it
/// is there); later calls pass the offset from the reply, which must be the size of `to`
/// (`ERR_REPLACE_STATE`). The last part gives `to` the time of `from`. Reply: `u64` offset for the
/// next call, `u64` size of `from`; the copy is done when the first is not less than the second.
pub const COPY_BELOW: u32 = 31;
/// Needs `RIGHT_WRITE`: path of a new folder. Reply: empty.
pub const MKDIR_BELOW: u32 = 32;

/// Ops 33-36: the user's trash can (ADR-0045 section 9). Object ops that need `RIGHT_WRITE`, and only
/// on the home folder itself (`ERR_DENIED`). An entry has a number, which is used once.
///
/// Path of a file, a link or a folder. Moves it to the trash in one transaction, with everything in
/// it. `ERR_INVALID_NAME` if the path is too long for `TRASH_LIST`. Reply: empty.
pub const TRASH_BELOW: u32 = 33;
/// `u32 start`. Reply: `u32 total`, then entries from `start` while they fit: `u64` number,
/// `u8 kind`, `u64 size` (0 for a folder), `u64 removed` (ns), `u16 from_len`, the path it had. The
/// path is empty if it is lost.
pub const TRASH_LIST: u32 = 34;
/// `u64` number, path. Moves the entry out of the trash to that path in one transaction. Never
/// replaces anything (`ERR_EXISTS`). Reply: empty.
pub const TRASH_RESTORE: u32 = 35;
/// `u64` number. Removes some of the entry for good, at most a few dozen files and folders. Reply:
/// `u8`, 1 when all of it is gone, 0 to call again.
pub const TRASH_PURGE: u32 = 36;

/// Ops 37-39: the user's own copies of the files in `/system/assets` (ADR-0064). Object ops that need
/// `RIGHT_WRITE`, and only on the home folder itself (`ERR_DENIED`). The first two also need the user to
/// have unlocked the system for the same grant (`ERR_SYSTEM_LOCKED`).
///
/// `u8 name_len`, name in `/system/assets`, path of a file: that file's bytes are shown and used instead of
/// the original, which stays. At most [`MAX_SYSTEM_FILE`] bytes. In one transaction. Reply: empty.
pub const SYSTEM_CHANGE: u32 = 37;
/// Name in `/system/assets`: the original again. Reply: empty. `ERR_NOT_FOUND` if it is not changed.
pub const SYSTEM_RESTORE: u32 = 38;
/// Empty. Reply: for each changed file `u8` ([`CHANGE_USED`] or [`CHANGE_SET_ASIDE`]), `u8 name_len`, name.
pub const SYSTEM_CHANGES: u32 = 39;

/// Ops 70-73: the user unlocks the system for changes (ADR-0064 section 3). The file manager can only
/// ask; the password comes through another endpoint, from the view behind Ctrl+Alt+Del.
///
/// Object op as `SYSTEM_CHANGE`. `u8`: 1 to ask, 0 only to look. The question stands for
/// [`SYSTEM_ASK_SECONDS`], and a new one replaces it. Reply: `u8` (`SYSTEM_*` state), `u32` seconds that it lasts.
pub const SYSTEM_ASK: u32 = 70;
/// Object op as `SYSTEM_CHANGE`. Empty. Locks the system again, and takes back a question. Reply: empty.
pub const SYSTEM_LOCK: u32 = 71;
/// Only on the `tfs-unlock` endpoint. Empty. Reply: `u8`, 1 if an unlock is asked for; `u8`, what it needs
/// (`NEEDS_*`); `u8`, 1 while the system is unlocked for anyone; `u8`, 1 while the user's changes are left out
/// because the desktop did not start with them.
pub const SYSTEM_ASKED: u32 = 72;
/// `SYSTEM_ASKED`: the disk is not encrypted, and a yes is enough.
pub const NEEDS_NOTHING: u8 = 0;
pub const NEEDS_PASSWORD: u8 = 1;
/// The disk has no password: its 24 recovery words.
pub const NEEDS_WORDS: u8 = 2;
/// Only on the `tfs-unlock` endpoint: the password or the words as typed, or nothing where none is needed. Unlocks the system
/// for the one that asked, for [`SYSTEM_UNLOCK_SECONDS`], after a snapshot of the changes. Reply: empty.
/// `ERR_NOT_FOUND` if nobody asks, `ERR_WRONG_SECRET`, `ERR_UNLOCK_COST`, `ERR_TRY_LATER`.
pub const SYSTEM_UNLOCK: u32 = 73;
/// Only on the `tfs-unlock` endpoint: the password or the words, as for `SYSTEM_UNLOCK`. Says whether they are right,
/// with the same wait after wrong ones, and opens nothing: the view behind Ctrl+Alt+Del asks before it allows less
/// protection (ADR-0028). Reply: empty. `ERR_WRONG_SECRET`, `ERR_UNLOCK_COST`, `ERR_TRY_LATER`.
pub const SYSTEM_CHECK: u32 = 80;
/// Only through `tfs-apps` as `updater`. Empty. Reply: `u32`, the highest security version that has worked on this
/// computer, 0 if there is none yet: a system with a lower one is not installed (ADR-0058). `ERR_LOCKED`, `ERR_NOT_KEPT`.
pub const LOWEST_SECURITY: u32 = 81;
/// Only through `tfs-apps` as the program that looks for updates, which has nothing else. Empty: what it has kept
/// (ADR-0058, `toren_update::watch`), [`UPDATE_NOTES_LEN`] bytes that are 0 if there is none. With so many bytes: keep them
/// instead. Reply: empty. `ERR_LOCKED`, `ERR_NOT_KEPT`.
pub const UPDATE_NOTES: u32 = 83;
pub const UPDATE_NOTES_LEN: usize = 16;
/// Path op on the `tfs` endpoint, for the desktop's start. Path of a file in `/system/assets`. Reply: `u64`, the
/// size of the user's file that is shown there, or 0: the original is.
pub const SYSTEM_OWN: u32 = 74;
/// On the `tfs-unlock` and `tfs` endpoints. Empty. The desktop has run for a while, so it works with the user's
/// changes, or the user turns the computer off, which says nothing against them. After two starts (each `SYSTEM_OWN` is one) without this, the changes are left out. Reply: empty.
pub const SYSTEM_RAN: u32 = 75;
/// Object op as `SYSTEM_CHANGES`. Empty. Reply: `u8`, 1 while the changes are left out as above; then for each
/// snapshot of them, the oldest first: `u64` number, `u64` when it was made (ns).
pub const SYSTEM_SAVED: u32 = 76;
/// Object op as `SYSTEM_CHANGE`. `u64` number of a snapshot: the changes are again as they were then, and the newer
/// snapshots go. 0: every file is the original again, after a new snapshot if one can be made. Reply: empty.
pub const SYSTEM_UNDO: u32 = 77;
/// Object op as `SYSTEM_CHANGE`. Empty. Use changes again that were left out. Reply: empty.
pub const SYSTEM_USE: u32 = 78;

/// Only through `tfs-apps`, and only for a folder in `/user/apps/linux/.files` or `/user/apps/windows/.old`: its path. Removes a part of what is in it,
/// and at last itself. Reply: `u8` 1 when it is gone, or was not there; ask again after 0.
pub const CLEAR: u32 = 79;

/// Tree ops, through a capability from `TREE`: files as Linux programs use them. They name objects
/// by number (`node`), which only works for those that the client found from the folder down, and
/// has not forgotten: the server keeps the last few thousand and those that are held. A symbolic
/// link is an object like others: the client decides where it leads.
///
/// Changes reach the disk within about a second, with `TREE_SYNC`, or when the last sender is gone.
/// If they cannot, every later op fails with `ERR_LOST`.
///
/// `META` is [`META_SIZE`] bytes: `u64 node`, `u64 size`, `u64 modified` (ns), `u32 links` (0: it has
/// no name any more), `u16 permissions` ([`NO_PERMISSIONS`]: never set), `u8 kind`, 0.
///
/// `u64 folder`, name. Reply: `META`.
pub const TREE_LOOKUP: u32 = 40;
/// `u64 node`. Reply: `META`.
pub const TREE_STAT: u32 = 41;
/// `u64 folder`, `u32 start`. Reply: `u32 total`, then entries from `start` while they fit:
/// `u64 node`, `u8 kind`, `u8 name_len`, name. This does not make the nodes known.
pub const TREE_LIST: u32 = 42;
/// `u64 file`, `u64 offset`, `u32 len`. Reply: the bytes, fewer at the end of the file or of the
/// message.
pub const TREE_READ: u32 = 43;
/// `u64 file`, `u64 offset` ([`APPEND`]: at the end), bytes. Reply: `u64`, the end of what was written.
pub const TREE_WRITE: u32 = 44;
/// `u64 file`, `u64 size`. Reply: empty.
pub const TREE_SIZE: u32 = 45;
/// `u64 link`. Reply: its target.
pub const TREE_READ_LINK: u32 = 46;
/// `u64 folder`, `u8 kind` (`KIND_FILE`, `KIND_DIR` or `KIND_SOCKET`), `u16 permissions`, name. Reply: `META`.
pub const TREE_CREATE: u32 = 47;
/// `u64 folder`, `u8 name_len`, name, target. Reply: `META`.
pub const TREE_CREATE_LINK: u32 = 48;
/// `u64 file`, `u64 folder`, name: one more name for the file. Reply: empty.
pub const TREE_ADD_NAME: u32 = 49;
/// `u64 folder`, name of a file, a link or an empty folder. Reply: empty.
pub const TREE_REMOVE: u32 = 50;
/// `u64 from`, `u64 to` (folders), `u8 name_len`, name, new name. As `RENAME`. Reply: empty.
pub const TREE_RENAME: u32 = 51;
/// `u64 node`, `u16 permissions`. Reply: empty.
pub const TREE_PERMISSIONS: u32 = 52;
/// `u64 node`, `u64 modified`. Reply: empty.
pub const TREE_MODIFIED: u32 = 53;
/// `u64 node`: it stays, also without a name, until `TREE_RELEASE`. Holding twice is as once.
/// Reply: empty.
pub const TREE_HOLD: u32 = 54;
/// `u64 node`. Reply: empty.
pub const TREE_RELEASE: u32 = 55;
/// Empty: write everything to the disk. Reply: empty.
pub const TREE_SYNC: u32 = 56;
/// Empty. Reply: `u64` bytes in all, `u64` free.
pub const TREE_SPACE: u32 = 57;
/// As `TREE_READ`, but the bytes are in shared memory, up to [`SHARED_BYTES`]. Reply: `u32` count, `u8` 1 if the client may
/// use them again for as long as it may what `TREE_COUNTS` says (0: a program can change them in its memory), and
/// a capability to map an object of [`SHARED_PAGES`] pages read-only. The bytes begin at its second
/// page. The server uses the object again for others: the first 8 bytes are 0 if it had begun to
/// before the client looked at them, and what the client read before that is then worth nothing.
pub const TREE_READ_SHARED: u32 = 58;
/// `u64 file` (held), `u64 offset` (a multiple of [`MAPPED_BYTES`]), `u8`: 0 to read, 1 to write, [`MAP_OR_COPY`]
/// to read if there is plenty of room, [`MAP_IF_WRITTEN`] to read if a client may write there. Reply: empty, and a
/// capability to map the [`MAPPED_BYTES`] bytes of the file from there. The memory is the same for all
/// clients, and goes when none of them holds the file. After the end of the file it is zeros, which stay
/// out of the file. What programs change there is saved with `TREE_SYNC`, when nobody holds the file any
/// more, and with other changes.
pub const TREE_MAP: u32 = 59;
/// Empty: a door, for a client that may not have the whole folder (ADR-0063). Reply: `u64` its number, and a
/// capability that takes only `TREE_STAT`, `TREE_READ`, `TREE_READ_SHARED`, `TREE_WRITE`, `TREE_SIZE`,
/// `TREE_PERMISSIONS`, `TREE_MODIFIED`, `TREE_MAP` and `TREE_PAGES`, and those only for files that `TREE_DOOR_FILE` named.
/// Everything else gets `ERR_DENIED`. `ERR_GRANTS_FULL` when the tree has too many doors.
pub const TREE_DOOR: u32 = 60;
/// `u64 door`, `u64 file`, `u8 rights` (`RIGHT_*`; to write there does not need `RIGHT_READ`): the door leads
/// to that file with these rights instead of those it had. 0: not any more. The file must be held, and the
/// door leads there only as long as it is. Reply: empty.
pub const TREE_DOOR_FILE: u32 = 61;
/// `u64 door`. All doors close with the tree too. Memory that was mapped through it stays mapped. Reply: empty.
pub const TREE_CLOSE_DOOR: u32 = 62;
/// `u64 file` (held), `u64 offset` (a multiple of [`MAPPED_BYTES`]): the [`MAPPED_BYTES`] bytes of the file from there, for a
/// program that wants a copy of them. Reply: `u32` bytes of the file, and a capability for a memory object with the pages
/// that hold them, and zeros after them, to map with `mem_map` (`LENT`). It works only for a short time. `ERR_GRANTS_FULL`: read
/// the file instead.
/// With a third field, `u8 more` (at most [`MORE_PAGES`]): also the parts after that one, as far as they are kept already, and no more
/// than so many. The reply then has another `u32` and another capability for each, in order.
pub const TREE_PAGES: u32 = 63;
/// A message has four capabilities.
#[allow(dead_code)] // for those who ask for them
pub const MORE_PAGES: u8 = 3;
/// `u64 folder`: whether somebody else has it, or a folder below it, as a tree. A program that runs has its own files so.
/// Reply: `u8`, 1 or 0.
pub const TREE_IN_USE: u32 = 64;
/// 16 bytes, chosen at random by the client: from now on files can be brought to this tree with `PICKED_FILE` by those who know
/// them, and its folder has a folder [`PICKED`] that is not on the disk. Two for each tree: the
/// next is `ERR_EXISTS`. Reply: empty.
pub const TREE_PICKS: u32 = 65;
pub const PICKED: &[u8] = b"picked";
/// `u64 folder`, names with `/` between them. As `TREE_LOOKUP` for each name in the folder before it, up to the first that
/// is not a folder. Reply: the `META` of `folder` and of each that is there, fewer if they do not fit or something else goes
/// wrong with the next, and one byte 0 at the end if nothing has the next name.
pub const TREE_WALK: u32 = 66;
/// Empty: one step towards that all room that was given back is free. TFS keeps the room of what was removed until
/// some more saves are done. Reply: `u8`, 1 while there is more to do.
pub const TREE_MAKE_ROOM: u32 = 67;
/// Empty: the tree's counts (ADR-0079). Reply: empty, and a capability to map one page read-only, the same for all clients of
/// the tree. It holds [`COUNTS`] `u64`. The first is 0 when the counts are worth nothing any more, and goes up when all answers may
/// have changed. That at [`count_of`] a node goes up when something about the node has: its `META`, where a link leads, which names there
/// are in a folder, or what is in a file, other than by programs in their memory (`TREE_MAP`), which begins with a change too. Each goes up before anybody gets an answer that shows the change. So what the server said about a node is
/// what it would say again, for as long as these two are as they were *before* it was asked. Only answers about nodes below
/// [`FIRST_OFF_DISK`] can be kept so. Not through a door.
pub const TREE_COUNTS: u32 = 68;
/// As `TREE_WRITE`, but the bytes are in memory that the client shares: `u64 file`, `u64 offset`, `u32` how many, up to
/// [`SHARED_BYTES`], and a capability to map that object read-only. They are its first ones. Reply: `u64`, where what
/// was written ends, and `u32` how many bytes that is, once the server does not use the memory any more. If there are fewer than
/// was asked for, something went wrong with the next one, and after a failure none of them is in the file. Not through a door,
/// whose holder cannot send capabilities.
pub const TREE_WRITE_SHARED: u32 = 69;
pub const COUNTS: usize = 512;
/// Nodes from here on are not on the disk ([`PICKED`]).
pub const FIRST_OFF_DISK: u64 = 1 << 55;

/// Where `node` is counted. Others can be too.
pub const fn count_of(node: u64) -> usize {
    1 + (node % (COUNTS as u64 - 1)) as usize
}

/// The program is as well served with a copy of the file, so the last places are kept for others.
pub const MAP_OR_COPY: u8 = 2;
/// Without such a client: `ERR_GRANTS_FULL`, and a copy is as good.
pub const MAP_IF_WRITTEN: u8 = 3;

pub const MAPPED_BYTES: usize = 64 << 10;

pub const SHARED_BYTES: usize = 128 << 10;
pub const SHARED_PAGES: u64 = 1 + (SHARED_BYTES / 4096) as u64;

/// The size of `META`.
pub const META_SIZE: usize = 32;
pub const NO_PERMISSIONS: u16 = u16::MAX;
/// The offset for `TREE_WRITE` at the end of the file.
pub const APPEND: u64 = u64::MAX;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;

/// `UNLOCK` secret kinds.
pub const SECRET_RECOVERY: u8 = 1;
pub const SECRET_PASSWORD: u8 = 2;
/// The longest password `UNLOCK` takes, in bytes.
pub const MAX_PASSWORD: usize = 1024;

/// `POOL_STATE` values. Locked: an encrypted pool waits for `UNLOCK`; every file request fails
/// with `ERR_LOCKED` until then.
pub const STATE_RAM: u8 = 0;
pub const STATE_LOCKED: u8 = 1;
pub const STATE_OPEN: u8 = 2;
pub const STATE_OPEN_ENCRYPTED: u8 = 3;

/// Grant rights. Every grant can read; `RIGHT_WRITE` adds changing (replace, create).
pub const RIGHT_READ: u8 = 1;
pub const RIGHT_WRITE: u8 = 2;

/// The largest file `REPLACE_*` takes, in bytes. The server stages the new contents in its
/// memory until `REPLACE_COMMIT` (ADR-0037: larger files will get in-place writes).
pub const MAX_REPLACE: u64 = 1024 * 1024;

/// The most bytes one `COPY_BELOW` copies.
pub const COPY_STEP: u64 = 1024 * 1024;

/// `SYSTEM_CHANGES`: the user's file is used, or the original is, because an update brought another one
/// than the user changed, or because no changes are used in this start.
pub const CHANGE_USED: u8 = 1;
pub const CHANGE_SET_ASIDE: u8 = 2;
/// The largest file `SYSTEM_CHANGE` takes: what the desktop takes as a wallpaper.
pub const MAX_SYSTEM_FILE: u64 = 16 << 20;

/// `SYSTEM_ASK` states.
pub const SYSTEM_LOCKED: u8 = 0;
pub const SYSTEM_WAITS: u8 = 1;
pub const SYSTEM_UNLOCKED: u8 = 2;
pub const SYSTEM_ASK_SECONDS: u64 = 120;
pub const SYSTEM_UNLOCK_SECONDS: u64 = 600;

/// Snapshots that `CHANGES_SAVE` keeps.
pub const MAX_CHANGES_KEPT: usize = 10;

pub const KIND_FILE: u8 = 1;
pub const KIND_DIR: u8 = 2;
/// A symbolic link, which Linux programs make. Only `LIST`, `REMOVE`, `RENAME` and
/// their `_AT` and `_BELOW` forms take one: the service never follows it, so a link cannot lead
/// anybody out of a granted folder.
/// Its size is the length of its target.
pub const KIND_LINK: u8 = 3;
/// A socket that a Linux program gave a name. Only tree ops know it: for all others it is an empty file.
pub const KIND_SOCKET: u8 = 4;
/// Fixed bytes of one `LIST` entry before its name.
pub const ENTRY_HEADER: usize = 10;
/// Fixed bytes of one `TRASH_LIST` entry before its path.
pub const TRASH_ENTRY_HEADER: usize = 27;
/// Fixed bytes of one `LIST_BELOW` entry before its name.
pub const TIMED_ENTRY_HEADER: usize = 18;

pub const ERR_MALFORMED: u32 = 1;
pub const ERR_NOT_FOUND: u32 = 2;
pub const ERR_EXISTS: u32 = 3;
pub const ERR_NOT_A_DIRECTORY: u32 = 4;
pub const ERR_IS_A_DIRECTORY: u32 = 5;
pub const ERR_NOT_EMPTY: u32 = 6;
pub const ERR_NO_SPACE: u32 = 7;
pub const ERR_INVALID_NAME: u32 = 8;
pub const ERR_INTERNAL: u32 = 9;
pub const ERR_NO_DISK: u32 = 10;
/// The disk driver did not answer (`DISKS`).
pub const ERR_DISK: u32 = 11;
/// The endpoint the request came through may not do this (the settings directories, see
/// `tfs-server/src/access.rs`).
pub const ERR_DENIED: u32 = 12;
/// A directory cannot be moved into itself (`RENAME`).
pub const ERR_INVALID_RENAME: u32 = 13;
/// The pool is encrypted and not unlocked yet.
pub const ERR_LOCKED: u32 = 14;
/// `UNLOCK`: no key slot opened with the secret.
pub const ERR_WRONG_SECRET: u32 = 15;
/// `UNLOCK`: the password slots need more Argon2id memory than this computer may spend.
pub const ERR_UNLOCK_COST: u32 = 16;
/// `UNLOCK`: the pool is not locked.
pub const ERR_NOT_LOCKED: u32 = 17;
/// The grant this capability carried was removed (`REVOKE`, `REVOKE_APP`).
pub const ERR_REVOKED: u32 = 18;
/// The server's grant table, or the app's share of it, is full.
pub const ERR_GRANTS_FULL: u32 = 19;
/// `REPLACE_*` out of order, or the byte count did not match.
pub const ERR_REPLACE_STATE: u32 = 20;
/// `REPLACE_BEGIN`: larger than [`MAX_REPLACE`].
pub const ERR_TOO_LARGE: u32 = 21;
/// `REPLACE_BEGIN`: other saves hold the staging memory; try again. `TREE`: another client has the folder of the installed apps,
/// or had it until now: that it is gone is heard a moment later.
pub const ERR_BUSY: u32 = 22;
/// The path or name is a symbolic link ([`KIND_LINK`]), which this op does not take.
pub const ERR_IS_A_LINK: u32 = 23;
/// Tree ops: changes that were already answered could not be written to the disk.
pub const ERR_LOST: u32 = 24;
/// Through `tfs-secrets`: the pool is in RAM, where nothing is kept (ADR-0048).
pub const ERR_NOT_KEPT: u32 = 25;
/// `SYSTEM_CHANGE` and `SYSTEM_RESTORE`: the user has not unlocked the system.
pub const ERR_SYSTEM_LOCKED: u32 = 26;
/// `SYSTEM_UNLOCK`: too many wrong passwords; wait before the next.
pub const ERR_TRY_LATER: u32 = 27;

#[allow(dead_code)] // the server does not print errors
pub fn error_text(code: u32) -> &'static str {
    match code {
        ERR_MALFORMED => "malformed request",
        ERR_NOT_FOUND => "no such file or directory",
        ERR_EXISTS => "already exists",
        ERR_NOT_A_DIRECTORY => "not a directory",
        ERR_IS_A_DIRECTORY => "is a directory",
        ERR_NOT_EMPTY => "directory not empty",
        ERR_NO_SPACE => "no space left",
        ERR_INVALID_NAME => "invalid name",
        ERR_NO_DISK => "no disk",
        ERR_DISK => "the disk driver did not answer",
        ERR_DENIED => "permission denied",
        ERR_INVALID_RENAME => "cannot move a directory into itself",
        ERR_LOCKED => "the disk is encrypted and locked",
        ERR_WRONG_SECRET => "wrong password or recovery key",
        ERR_UNLOCK_COST => {
            "this computer has too little memory for the password; use the recovery key"
        }
        ERR_NOT_LOCKED => "not locked",
        ERR_REVOKED => "access was removed",
        ERR_GRANTS_FULL => "too many open files",
        ERR_REPLACE_STATE => "save interrupted",
        ERR_TOO_LARGE => "file too large to save",
        ERR_BUSY => "busy, try again",
        ERR_IS_A_LINK => "is a symbolic link",
        ERR_LOST => "earlier changes could not be saved",
        ERR_NOT_KEPT => "there is no disk to keep it on",
        ERR_SYSTEM_LOCKED => "the system is locked for changes",
        ERR_TRY_LATER => "too many wrong passwords, wait a while",
        _ => "internal error",
    }
}

pub fn decode(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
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

pub fn encode(buf: &mut [u8], op: u32, length: usize) -> Result<usize, DecodeError> {
    header(buf, PROTOCOL, VERSION, op, 0, length)
}

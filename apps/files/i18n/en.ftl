# Files, the file manager (apps/files, ADR-0045). English is the source
# (ADR-0033 section 6). File and folder names are data, never translated.

files-title = Files

# The bar.
back = Back
forward = Forward
up = Up
refresh = Refresh
menu = Menu

# The commands, in the menus.
new-folder = New folder
new-document = New text document
new-shortcut = New shortcut
open = Open
show-in-files = Show in Files
open-with = Open with…
start-file = Start locked in…
start-windows = Start…
rename = Rename
cut = Cut
copy = Copy
paste = Paste
remove = Delete
create = Create
cancel = Cancel
stop = Stop

# The keys of a command, at the end of its line in a menu.
keys-rename = F2
keys-refresh = F5
keys-cut = Ctrl+X
keys-copy = Ctrl+C
keys-paste = Ctrl+V
keys-remove = Delete
keys-new-folder = Ctrl+Shift+N

# The sidebar.
places = Places
place-home = Home
place-desktop = Desktop
place-documents = Documents
place-pictures = Pictures
place-downloads = Downloads
place-music = Music
place-videos = Videos
place-system = System
place-network = Network
network-later = Toren has no network yet
network-later-help = Shared folders will be shown here.

# The columns, and the mark on the one the list is sorted by.
contents = Contents of the folder
name = Name
modified = Modified
kind = Type
size = Size
ascending = Lowest first
descending = Highest first

# What an entry is. $type is the end of its name, such as PNG.
kind-folder = Folder
kind-file = File
kind-typed = { $type } file
kind-link = Link
kind-shortcut = Shortcut
size-bytes = { $n } B
size-kb = { $n } KB
size-mb = { $n } MB
size-gb = { $n } GB

# The bottom line.
items = { $n ->
    [one] 1 item
   *[other] { $n } items
}
empty = This folder is empty.
new-folder-name = Name of the new folder: { $name }|
new-document-name = Name of the new text document: { $name }|
rename-to = New name: { $name }|
remove-file = Delete “{ $name }” for good?
remove-folder = Delete “{ $name }” and everything in it for good?
copying = Copying… { $n } done
removing = Deleting… { $n } done
stopped = Stopped. What was finished stays.
cut-done = “{ $name }” moves when you paste it.
copy-done = “{ $name }” is copied when you paste it.
links-skipped = Copied, but without { $n ->
    [one] a link
   *[other] { $n } links
}.
no-app = No app can open “{ $name }” yet.
not-opened = “{ $name }” could not be opened.
no-choice = The choice of a program cannot be opened now.
link-closed = This is a link made by a Linux program. Files does not follow links.

error-not-found = It is no longer there.
error-denied = That is not allowed here.
error-no-space = The disk is full.
error-exists = That name is already taken here.
error-name = A name cannot contain / or be longer than 255 bytes.
error-into-itself = A folder cannot be put inside itself.
error-busy = The disk is busy. Try again.
error-failed = That did not work.

# Instead of the folder.
opening = Opening your files…
access-off = Files may not see your files
access-off-help = Turn it on in the Apps menu, under App permissions.
access-none = Your files cannot be reached now
try-again = Try again

# The trash can. $folder is a path below the home folder.
place-trash = Trash
restore = Restore
remove-for-good = Delete for good
empty-trash = Empty the Trash
trash-contents = Contents of the Trash
removed = Deleted
was-in = Was in
trashed = “{ $name }” is in the Trash.
trash-no-space = The disk is full. Shift+Delete deletes without the Trash.
restored = “{ $name }” is back in { $folder }.
restored-home = “{ $name }” is back in Home.
restore-first = Restore it first, then open it.
trash-is-empty = The Trash is empty.
empty-question = Delete { $n ->
    [one] the only thing
   *[other] all { $n } things
} in the Trash for good?

# The system, from its root folder.
system-items = { $n ->
    [one] 1 item
   *[other] { $n } items
}. You can look here, but not change anything.
system-empty = Nothing to show. Settings and saved passwords are never listed here.
system-only-look = You can look at the system here, but not change it.
system-closed = The system cannot be shown right now.

# Changing files of the system, after an unlock (ADR-0064).
system-unlock = Change system files…
system-waits = Press Ctrl+Alt+Del and answer there. No program can listen to what you type in that view.
system-open = Unlocked for { $n } more min. Copy a file of yours, then replace one in system/assets with it.
system-locked-again = The system is locked again.
system-only-replace = Files in system/assets can be replaced. Nothing else in the system can be changed.
replace = Replace
restore-original = Restore the original
lock-now = Lock now
replaced = “{ $name }” is now your own file. The original is kept.
replaced-logo = “{ $name }” is now your own file. It is drawn on a wallpaper of your own.
original-back = “{ $name }” is the original again.
kind-own = Your own
kind-own-aside = Your own, not in use
error-too-large = The file is too large for this.
undo-changes = Undo changes…
go-back = Go back
states = Go back in the changes of system files to:
state-at = As it was { $time }
state-original = The system as it came with Toren
states-help = Your own files at home are not touched.
undo-all-question = Use the original of every system file again?
undo-question = Go back to how it was { $time }?
undo-later-question = Go back to how it was { $time }? Later states are lost.
undone = Your system files are as they were { $time }.
undone-all = Every system file is the original again.
use-again = Use them again
used-again = Your own system files are used again from the next start.
system-skipped = Your own system files are not used: the desktop stopped early twice with them.

# The apps' private data, after the same unlock (ADR-0045 section 10).
place-apps = App data
apps-closed = Here is what your apps have saved
apps-closed-help = It can hold passwords and cookies, so it opens only after Ctrl+Alt+Del.
apps-unlock = Open app data…
apps-open = Unlocked for { $n } more min. Changes here can break an app.
apps-copy-first = Copy “{ $name }” to a folder of your own first, then open it.
apps-empty = No app has saved anything yet.

# The desktop itself, which Files draws (ADR-0081).
desktop-contents = The desktop
more-entries = { $n } more…

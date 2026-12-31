# The trusted file dialog (apps/powerbox, ADR-0037). English is the source
# (ADR-0033 section 6). File and folder names are data, never translated.

open-title = Open file: { $app }
save-title = Save file: { $app }
folder-title = Choose folder: { $app }
open-hint = Choose a file to open.
open-write-hint = Choose a file to open. The app will be able to change it.
save-hint = Choose a folder and type a name to save under.
folder-hint = Choose a folder for the app.
# Shown for a read-write folder pick, in plain words (ADR-0037 section 3).
folder-write-warning = The app will be able to see and change everything in { $folder }.
folder-read-warning = The app will be able to see everything in { $folder }.
up = Up
cancel = Cancel
open = Open
save = Save
choose-folder = Choose this folder
# A folder in the list: its name and a slash.
entry-folder = { $name }/
file-name = File name: { $name }
# The app's own filter label, then its extensions.
filter = Showing: { $label } ({ $extensions })
empty-folder = This folder is empty.
error-list = This folder cannot be opened.
error-name = Type a valid file name.
more-above = { $count } more above
more-below = { $count } more below

# The check box under a pick (ADR-0037 section 4): off by default.
keep-file = Let { $app } open this file again later
keep-folder = Always allow { $app } in { $folder }
# The check box when an installed Linux app opens a file, off by default.
read-only = Read only: the app cannot change it

# An app's Permissions page (ADR-0037 section 5).
# The question before a program from a file starts.
start-title = Start an unknown program?
start-question = Start “{ $name }”?
start-from = It is not from the app library.
start-locked = It runs locked in: no network, and none of your files.
start-folder = What it saves is deleted before the next one starts.
start-windows = It runs in Wine: it can reach the internet, but not your files.
start-windows-folder = It gets a C: drive of its own, which other programs cannot see.
start = Start

# The question when an installed app tries to reach the home network.
home-title = Reach your home network?
home-app = “{ $name }”
home-question = wants to reach a device on your home network.
home-what = Your router, printers and other people’s devices are there.
home-later = The padlock at the top of the screen lets you change it later.
home-allow = Allow
home-deny = Don’t allow

page-title = Permissions: { $app }
page-intro = What { $app } may do. Changes take effect at once.
page-internet = May use the internet
page-network = May reach other devices on your home network
page-sound = May play sound
page-all-files = May use all your files: see, change and delete them
page-not-all = Never settings, saved passwords or what other apps keep.
# Where the app's pictures are made. The middle ones are always and never the card.
page-graphics = Draws with:
page-graphics-automatic = Automatic
page-graphics-always = Graphics card
page-graphics-never = Processor
page-graphics-card = From its next start it draws with the graphics card.
# The same, for one that needs a part of its own for that, which the app library fetches as an update.
page-graphics-fetch = It draws with the graphics card once the App library has updated it.
page-graphics-processor = From its next start it draws with the processor.
page-no-camera = Camera and microphone: Toren cannot use them yet.
page-files = May ask to open and save files
page-write = May change the files it opens, and folders
# For the file manager, which has the whole home folder (ADR-0045).
page-home = May see everything in your home folder and look at the system’s files, except settings and what other apps keep for themselves
page-home-write = May change, move and delete it
page-nothing-declared = This app cannot ask for files.
page-granted = Files and folders it may use:
page-none = Nothing yet.
# One granted file or folder: its name, what the app may do with it, and
# how long.
page-row = { $name } ({ $kind ->
    [folder-write] folder, can change
    [folder-read] folder, read only
    [file-write] file, can change
   *[file-read] file, read only
}, { $lifetime ->
    [kept] always
   *[session] until the app closes
})
page-remove = Remove
page-add-folder = Add folder...
page-remove-all = Remove all
page-close = Close
page-error-add = The folder could not be added.
page-error-rights = That could not be changed.
page-back = Back

# The list of all apps and what each may do.
list-title = App permissions
list-intro = What each program may do. Changes take effect at once.
list-all = All apps
list-internet = Internet
list-home = Home network
list-sound = Sound
list-files = Files
list-all-files = All my files
list-off = Off
list-fixed = Allowed, always
list-allowed = Allowed
list-denied = Not allowed
list-toren = { $app } is a part of Toren.
list-linux = { $app } is a Linux program.
list-windows = { $app } is a Windows program.
list-none = No program asks for this.
list-choose = Choose a program to change what it may do.
list-allow = Allow
list-deny = Don’t allow
list-open = Change...

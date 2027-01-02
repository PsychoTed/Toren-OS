# The app library (apps/library). English is the source (ADR-0033 section 6).

library-title = App library
search = Type to search: { $text }|
refresh = Update the list
show = Show
back = Back
install = Install
update = Update
update-all = Update all
remove = Remove
stop = Stop
apps = Apps
about = About the app
confirmed = Confirmed publisher ({ $n })
not-confirmed = Not confirmed ({ $n })
installed = Installed ({ $n })
outdated = Newer versions: { $n }
untranslated = Translations to fetch: { $n }
categories = Categories
all-apps = All
games = Games
office = Office
graphics = Pictures
sound-and-video = Sound and video
internet = Internet
education = Education
science = Science
development = Development
utilities = Utilities
system = System
not-confirmed-warning = Flathub has not confirmed who publishes these apps. Install those that you trust.
source = The apps come from Flathub. Toren is not a part of Flathub, nor approved by it. Flathub's terms: { $address }
privacy = What you search for stays in this computer. Flathub sees your internet address, which apps you install and in which language.
first-time = The list of apps is being fetched for the first time.
no-list = There is no list of apps yet. Choose Update the list.
none-installed = No apps are installed yet.
nothing-found = Nothing found
is-installed = Installed
is-coming = Being fetched
is-waiting = Waiting to be fetched
is-tried-again = Is tried again
is-outdated = Newer version
is-untranslated = Translation to fetch
is-over = No longer maintained
not-possible = Cannot be installed

# Who publishes it.
publisher = Flathub has confirmed that { $who } publishes this app. That says who made it, not that it is safe.
publisher-login = Flathub has confirmed that { $who } on { $place } publishes this app. That says who made it, not that it is safe.
publisher-no-name = Flathub has confirmed the publisher of this app. That does not mean that it is safe.
publisher-not-confirmed = Flathub has not confirmed who publishes this app. Install it if you trust it.

# The page of an app. One line each: at most about 84 letters.
over = Nobody maintains this app any longer:
cannot-install = Toren cannot install it: it fetches a part of itself from somewhere else.
newer = There is a newer version: { $fetch } MB to fetch. The app keeps its files.
translation = The translation to your language is not here yet: { $fetch } MB to fetch.
asks = What it asks for
asks-internet = The internet. It gets that.
asks-files = Your files. It does not get them, only a folder of its own.
asks-x11 = Windows by X11, an older system that Toren does not have. It may not start.
asks-devices = Devices, such as cameras and game controllers. It does not get them.
asks-system = The services of the system. It does not get them.
asks-nothing = Nothing more than a window and a folder of its own.
sizes = Fetches { $fetch } MB and takes { $size } MB on the disk.
runtime-sizes = Also fetches what it runs on: { $fetch } MB, { $size } MB on the disk. Apps share that.
runtime-there = What it runs on is there already.
developer = Made by: { $who }
licence = Licence: { $licence }
id = Id: { $id }
version = Installed version: { $version }

# What the service does.
fetching-list = Fetching the list of apps…
fetching-icons = Fetching the apps' pictures, { $done } of { $of } MB. You can install apps meanwhile.
fetching-new-icons = Fetching new pictures of apps…
fetching-runtime = { $app }: fetching and saving what it runs on, { $done } of { $of } MB
fetching-app = { $app }: fetching and saving the app, { $done } of { $of } MB
installing = { $app }: installing…
removing = { $app }: removing…
cleaning-up = { $app }: removing what was fetched…
done = { $app } is installed. You find it in the menu, under Installed.
done-proton = { $app } is installed. Start the game again.
done-wine = { $app } is installed. Open a Windows program in Files to start it.
updated = { $app } is updated. If it is open, start it again.
all-updated = All apps have their newest version.
gone = { $app } is not installed.

# Why it failed.
no-service = The service that installs apps does not answer.
offline = This computer has no network. Connect to one and try again.
no-answer = Flathub does not answer. Try again in a while.
distrusted = The server could not prove that it is Flathub, so nothing was fetched. Check that the clock is right.
strange-answer = Flathub answered something that cannot be used.
wrong-signature = What Flathub sent is not signed as it should be, and it is not used.
old-list = Flathub sent an older list than before, and it is not used.
not-there = Flathub does not have this app any longer. Update the list.
is-not-installed = The app is not installed.
terminal-busy = The terminal is installing something. Try again when it is done.
no-space = The disk is full: { $mb } MB are missing.
disk-full = The disk became full before everything was installed.
no-memory = There is not enough memory. Close a few programs and try again.
disk-trouble = The files could not be written (error { $code }).

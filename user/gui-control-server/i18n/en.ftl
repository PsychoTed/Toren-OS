# Desktop (gui-control-server): start menu tree, ADR-0031 section 2.

menu-group-programs = Programs
menu-group-games = Games
menu-group-tools = Tools
menu-group-setup = Install Toren
menu-group-places = Places
menu-group-settings = Settings
menu-group-power = Power

menu-app-terminal = Terminal

menu-place-home = Home
menu-place-documents = Documents
menu-place-pictures = Pictures
menu-place-downloads = Downloads
menu-place-music = Music
menu-place-videos = Videos

menu-settings-localisation = Localisation
menu-settings-localisation-hint = Language and keyboard layout
menu-settings-appearance = Appearance
menu-settings-appearance-hint = Theme and colours
menu-settings-autohide-off = Hide panels: off
menu-settings-autohide-on = Hide panels: on
menu-settings-autohide-hint = Hide the panels while a window is maximized
menu-settings-permissions = App permissions
menu-settings-permissions-hint = What each program may do

menu-power-off = Power off (P)
menu-power-restart = Restart (R)
menu-power-off-question = Power off?
menu-power-restart-question = Restart?
menu-power-cancel = Cancel
menu-power-confirm = Confirm
menu-remove-question = Remove this program?
menu-remove-files = All on its C: goes too
menu-remove-confirm = Remove
menu-start-wine = Start with Wine
menu-start-proton = Start with Proton
menu-move-to = Move to
menu-not-moved = { $app } could not be moved
dock-pin = Pin to the dock
dock-unpin = Unpin from the dock
dock-not-pinned = { $app } could not be pinned
dock-full = The dock has no room for { $app }
dock-close = Close the window
dock-close-all = Close all its windows
menu-remove-ask = Remove this program
menu-proton-question = Get Proton?
menu-proton-why = It draws with Direct3D
menu-proton-get = Get Proton
menu-open-question = Open this type with
menu-shortcut = Put on the desktop
menu-shortcut-question = Shortcut to
shortcut-no-program = The program of this shortcut is not installed
shortcut-not-made = No shortcut to { $app } could be made

# Shown when an entry's app is not installed yet.
# Secure attention view (Ctrl+Alt+Del): the letter in brackets is the key.
trusted-reset-appearance = Reset appearance (T)
trusted-back = Back to desktop (Esc)
# Files asks for an unlock (ADR-0064): two lines, the button, and what may go wrong.
trusted-unlock-ask = Files asks to open the system and app data
trusted-unlock-password = Your password allows it for 10 minutes.
trusted-unlock-words = Your 24 recovery words allow it for 10 minutes.
trusted-unlock-confirm = This allows it for 10 minutes.
trusted-unlock-yes = Allow (Enter)
trusted-unlock-checking = Checking...
trusted-unlock-caps = Caps Lock is on
trusted-unlock-wrong = Wrong password
trusted-unlock-wrong-words = Those are not the 24 words. Check the spelling.
trusted-unlock-wait = Too many wrong passwords. Wait before you try again.
trusted-unlock-gone = Files no longer asks. Start again from Files.
trusted-unlock-failed = That did not work. Nothing is unlocked.
# Somebody wants less protection (ADR-0028): what changes, one line each, and what allows it.
trusted-protect-ask = Allow less protection?
trusted-protect-threads-guard = Virtual machines apart, web pages if cores allow
trusted-protect-threads-one = Only one thread of each core is used
trusted-protect-threads-apart = Two programs never share a core at the same time
trusted-protect-threads-shared = Programs may share a core at the same time
trusted-protect-barrier-on = The barrier between programs is on
trusted-protect-barrier-off = The barrier between programs is turned off
trusted-protect-branches-all = The system is shielded from every program (Spectre)
trusted-protect-branches-guard = The system is shielded only from foreign programs
trusted-protect-branches-off = The system is not shielded from programs (Spectre)
trusted-protect-cards-all = Network cards that can reach all memory are used
trusted-protect-cards-shielded = Network cards that can reach all memory are left out
trusted-protect-confirm = Allow it only if you chose it yourself.
trusted-protect-password = Your password allows it.
trusted-protect-words = Your 24 recovery words allow it.
trusted-protect-gone = Nobody asks any longer. Start again from Settings.
trusted-protect-failed = That did not work. Nothing is changed.
# The disk manager has a plan (ADR-0078): the title, which the code follows, and how each line begins.
trusted-plan-disk = Change this disk? Type
trusted-plan-which = Disk
trusted-plan-empty = Everything goes. Partitions:
trusted-plan-delete = Delete
trusted-plan-format = Erase and format
trusted-plan-new = New partition
trusted-plan-repair = Repair the partition table
trusted-plan-hint = This cannot be undone. Type the code above.
trusted-plan-wrong = That is not the code above.
trusted-plan-gone = Nobody asks any longer. Start again from Disks.
trusted-plan-failed = That did not work. Nothing is changed.
trusted-plan-long = Too many changes for this screen. Take fewer at a time.

# Theme preview (ADR-0043): the question, with the seconds left after it.
trusted-trial-question = Keep this look?
trusted-trial-scale = Keep this size?
trusted-trial-resolution = Keep this resolution?
trusted-trial-keep = Keep (Super+K)
trusted-trial-back = Go back

menu-not-installed = Not installed yet

# Full-screen indicator (ADR-0024, ADR-0033 section 8).
window-fullscreen-leave = { $app } fills the screen: press F11 or Esc to leave
window-fullscreen-leave-f11 = { $app } fills the screen: press F11 to leave
# Marker in the title bar of a trusted system dialog (ADR-0024 section 4, ADR-0037).
window-trusted-mark = System

# An app crashed (DOS-202): a fault, or a panic. { $app } is its menu label.
app-stopped-unexpectedly = { $app } stopped unexpectedly
window-no-memory = There is not enough memory for another window

# An installed Linux program that did not start from the Apps menu (ADR-0065).
linux-app-starting = { $app } is starting
linux-app-slow = { $app } is still starting. That can take minutes from a slow disk
linux-app-no-window = { $app } ended without showing a window
linux-app-running = { $app } is already running
linux-app-one-file = { $app } is open and takes no more files. Close it first, then open the file
linux-app-full = { $app } cannot start: not enough memory is free. Close another app first
linux-app-gone = { $app } is no longer installed
linux-app-failed = { $app } could not be started
linux-file-not-opened = { $app } could not be opened
linux-file-no-app = No app here opens { $app }
linux-app-removed = { $app } is removed
linux-app-open = { $app } is open. Close it before you remove it
linux-app-not-removed = { $app } could not be removed
app-rights-not-changed = What { $app } may do could not be changed
linux-file-title = Unknown Linux program
linux-file-no-program = { $app } is not a program that this kind of computer can run
linux-file-no-wine = { $app } is a Windows program. Those need Wine, which is in the app library
linux-app-no-proton = { $app } draws with Direct3D. That needs Proton, which is in the app library
app-waits = (being fetched)
linux-app-other-engine = { $app } is open. Close it first, then choose what it starts with
linux-file-first = { $app } starts soon. Its C: drive is made first, which takes a minute or more
linux-file-no-libraries = { $app } needs libraries that are not here. They come with an app from the app library

# The user's own system files are left out, because the desktop did not last a minute with them, twice (ADR-0064).
system-files-skipped = Your own system files are not used: the desktop stopped twice. See System in Files.

# Toren looks for updates by itself (ADR-0058). { $app } is the version, and then a number of days over 30.
update-found = Toren OS { $app } is available. See Updates in Settings.
update-blind = Toren has not been able to look for updates for { $app } days. See Updates in Settings.

# A driver package for a graphics card is about to be fetched, and the user was never asked (ADR-0071). Drivers is the page with that name in Settings.
driver-fetched = Toren fetches a driver from GitHub. To turn that off: Settings, Drivers.

# Once after a start, while programs that were chosen in the installer are not here yet.
programs-coming = Toren fetches the programs you chose as soon as there is a network. Follow them in the app library.

# The Wi-Fi panel under the tray's network icon. The name of the network comes after wifi-joined and wifi-joining, and under wifi-password.
wifi-no-service = Wi-Fi is not available on this computer
wifi-broken = The Wi-Fi service does not answer
wifi-joined = Connected to
wifi-joining = Connecting to
wifi-starting = Starting Wi-Fi...
wifi-no-card = No Wi-Fi card that Toren can use
wifi-lost = The connection was lost
wifi-idle = Not connected
wifi-cable = The network cable is used.
wifi-less-protected = The network card is less protected here.
wifi-searching = Looking for networks...
wifi-none = No networks in reach
wifi-search = Search again
wifi-leave = Disconnect
wifi-connect = Connect (Enter)
wifi-back = Back (Esc)
wifi-password = Password for
wifi-short = 8 to 63 characters, without å, ä and ö
wifi-wrong = Wrong password
wifi-not-found = The network is out of reach
wifi-slow = No answer yet. Try again, or wait.
wifi-other = Toren cannot log in to this kind of network
wifi-keep = Remember this network (Tab)
wifi-remembered = Toren joins it by itself after a start
wifi-readable = Whoever takes the disk can read the password
wifi-no-disk = Not saved: Toren runs without a disk
wifi-full = Not saved: Toren remembers 16 already
wifi-not-saved = Not saved: the disk does not answer
wifi-row-joined = Connected
wifi-row-known = Saved
wifi-row-open = Open
wifi-row-other = Unsupported

# The panel under the loudspeaker.
volume-title = Sound
volume-now = Volume
volume-off = Sound is turned off
volume-none = No usable sound controller
volume-outputs = No sound over HDMI yet
volume-turn-off = Turn sound off (Enter)
volume-turn-on = Turn sound on (Enter)

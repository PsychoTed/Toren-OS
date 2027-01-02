# Settings (apps/settings). English is the source (ADR-0033 section 6).

settings-title = Settings
pages = Pages
appearance = Appearance
theme = Theme
# Above a row of samples in the colours the desktop uses now.
# A line of sample text in the theme's colours.
# Below the text of the button that exports.
export-hint = Save your colours, corners and glass as a theme file.
export = Export to a file...
# The kind of file, in the file dialog's list.
theme-files = Theme files
# $name is the file's name.
exported = Saved as { $name }
error-settings = The settings service does not answer. Try again.
error-dialog = The file dialog could not open. Try again.
error-not-allowed = This app may not ask for files. You can allow it under App permissions.
error-disk-full = The disk is full. The file was not saved.
error-disk-locked = The disk is locked. The file was not saved.
error-save = The file could not be saved.

# Above the theme buttons. Pressing one shows it; the desktop then asks.
try-hint = Press a theme to try it for 15 seconds.
theme-night = Night
theme-day = Day
theme-high-contrast = High contrast
import = Import a theme...
import-hint = Add a theme from a file.
importing = Checking the theme file...
# $name is the theme's ID in every message below.
imported = { $name } is added. Press it to try it.
import-exists = { $name } is already saved. Nothing was changed.
import-full = You have 8 saved themes, the most there is room for. Nothing was added.
import-invalid = This file is not a valid theme. Nothing was added.
import-contrast = This theme's texts would be too hard to read. Nothing was added.
import-reserved = This theme uses a colour kept for system dialogs. Nothing was added.
import-too-large = This file is too large to be a theme. Nothing was added.
import-unreadable = The file could not be read. Nothing was added.
import-failed = The theme could not be added. Try again.
# The question is in a panel at the top of the screen.
try-shown = Trying { $name }. Answer at the top of the screen to keep it.
try-missing = { $name } is no longer saved.
try-unusable = { $name } is damaged and cannot be used.
try-failed = { $name } could not be shown. Try again.

# The page about the screen. It is also the button that opens it, with room for 11 letters.
display = Display
# Above a button for each size, such as 125 %.
scale-hint = The size of texts, buttons and windows:
# A button: the size is chosen from the screen.
scale-automatic = Automatic
scale-automatic-hint = Automatic chooses the size from how many pixels your screen has and how large it is.
# Above the buttons with how many columns and rows the desktop is drawn in, such as 1920 × 1080.
resolution = Pixels to draw:
resolution-hint = Toren enlarges the picture to the whole screen. The screen's own mode does not change. Half is the fastest.
# The question is in a panel at the top of the screen.
display-trial = Your choice shows at once. Answer at the top of the screen to keep it, or the old one is back after 15 seconds.
display-failed = It could not be changed. Try again.

# The page about the logs. It is also the button that opens it.
logs = Logs
logs-hint = The logs tell what the system and its programs did. They help to find out what went wrong.
# A check box.
hardware-log = Log what the hardware does
hardware-log-hint = Your choice is remembered after a restart when Toren is installed on a disk.
hardware-log-failed = The hardware log could not be turned on or off. Try again.
hardware-log-not-kept = This applies now, but the choice could not be saved for the next start.
# TOREN-LOGS is a name and is not translated.
logs-save-hint = Save all the logs as a file on a USB stick with a partition named TOREN-LOGS. The file is not encrypted.
logs-save-warning = A USB mouse or keyboard stops while the logs are saved, usually for a few seconds.
logs-save = Save the logs
logs-saving = Saving the logs. Leave the USB stick in...
# $name is the file's name.
logs-saved = Saved on the USB stick as { $name }
logs-no-stick = No USB stick has a partition named TOREN-LOGS. Nothing was saved.
logs-two-sticks = More than one partition is named TOREN-LOGS. Leave one in and try again.
logs-stick-unusable = The USB stick could not be used. Try again, or try another one.
logs-stick-silent = The USB stick did not answer in time. Try again, or try another one.
logs-busy = The logs are being saved already.
logs-usb-off = USB is turned off in this start of Toren. Nothing was saved.
logs-not-saved = The logs could not be saved. Try again.
logs-no-answer = The log service does not answer. Try again.

# The page about the time, and the button that opens it, with room for 11 letters.
time = Date and time
# $text is what the user has typed, and | marks where the next letter comes.
city-search = Type to search for a city or country: { $text }|
# The list's name, for screen readers.
cities = Cities
no-city = No city fits. Try another city in the same time zone.
use-city = Use this city
# $name is a city.
time-zone-saved = Toren now shows the time in { $name }.
time-not-saved = The choice could not be saved. Try again.
# A button that shows the rest of the page's settings, and hides them again.
more-options = More options
# A check box. The clock inside the computer that runs while it is off.
hardware-clock = This computer's own clock shows local time
hardware-clock-hint = Choose this if you also run Windows here. It only matters until Toren has got the time from the network.

# The page about the language and the keyboard layout. `language` is the button that opens it.
language-and-keyboard = Language and keyboard
# Above a button for each language, with its own name.
language-hint = The language of Toren's texts:
# Above a button for each layout.
keyboard-hint = The keyboard layout:
keyboard-us = US English
keyboard-swedish = Swedish
# $text is what the user has typed, and | marks where the next letter comes.
keyboard-try = Type here to try the keyboard: { $text }|
language-kept = Your choices are remembered after a restart when Toren is installed on a disk.
keyboard-password = On an installed disk, your choices also apply where you type its password at start.
language-not-saved = The choice could not be saved. Try again.

# The page about the network cards. It is also the button that opens it.
network = Network
# "it" is the network card.
network-hint = Toren keeps the driver of a network card apart from everything else. To also keep the card itself out of Toren's memory, the computer needs an IOMMU.
# A check box.
network-cards = Use a network card that this computer cannot shield
network-risk = It gives you Wi-Fi and cable on computers without a working IOMMU. But whoever takes over the driver or the card, for example over Wi-Fi, may then read and change everything on the computer.
network-off = Without it such a card is not used, and a USB network adapter still works. A change may restart the network: it is gone for some seconds, and downloads stop.
network-not-installed = Toren was not started from a disk that it is installed on, so the choice cannot be saved here. On the boot line, cards=shielded does the same.

# The page about protection and speed. It is also the button that opens it.
security = Security
security-hint = More protection can make the computer slower. You choose how much.
# The three levels, buttons in a row.
level-locked = Locked
level-recommended = Recommended
level-fast = Fast
level-locked-hint = Every choice at its safest. Heavy work can be clearly slower, and a network card that this computer cannot shield is not used. A network adapter on USB still works.
# The same where no choice costs speed.
level-locked-cards = A network card that this computer cannot shield is not used, so built-in Wi-Fi and cable may stop working. A network adapter on USB still works. It costs no speed.
level-recommended-hint = Toren's own choice, a middle way. All network cards work. What Toren does not stop yet is listed below.
level-fast-hint = Full speed. A hostile program may read traces of other programs and the system, such as passwords and keys. Choose it for a computer that only runs programs you trust.
level-own-hint = Choices of your own. Press a level to go back to it.
# Lines that lead to more, each with a hint below.
security-guards = Protections
security-guards-hint = What this processor needs, what is on, and what it costs
security-always = Always on
security-always-hint = What no program and no choice can turn off
security-missing = Not protected yet
security-missing-hint = What Toren does not stop today
security-back = Back
security-undo = Undo
security-save = Save
security-weaker = This is less protection. It needs your approval behind Ctrl+Alt+Del.
security-stronger = This is more protection.
security-not-installed = Toren was not started from a disk that it is installed on, so choices cannot be saved here. Toren uses the recommended level.
# What a protection does now, below its name in the list, and also a box or a button.
state-on = On
state-off = Off
state-needed = Needed by this processor, and on
state-lacking = Needed by this processor, but missing
state-unneeded = This processor does not have the flaw
state-itself = Done by the processor itself
state-nothing = This processor has nothing for it
state-one-thread = This processor has one thread in each core
state-unknown = Toren cannot tell on this computer
state-later = Chosen, and applies from the next start
state-unsaved = No choice is saved, so all are used
# Two threads in one processor core. Four buttons in a row.
threads = Two threads in one core
threads-one = One at a time
threads-apart = Kept apart
threads-guard = Balanced
threads-shared = Shared
threads-one-hint = Half of the threads rest, so nothing leaks between them. At worst, heavy work on every core gets half the speed. Other work hardly notices.
threads-apart-hint = Two programs never use the same core at the same time. When many work at once it can cost up to half the speed, otherwise nothing.
threads-apart-leaks = Two programs never use the same core at the same time. But this processor also leaks from the system itself, which only one thread at a time stops.
threads-guard-hint = Virtual machines never share a core, and with more than two cores web pages do not either. Other programs do, so one may find out what another does.
threads-guard-leaks = Virtual machines never share a core, and with more than two cores web pages do not either. The others do, and here they leak to each other and from the system.
threads-shared-hint = Full speed. One program may find out what another does on the same core.
# Where nothing can be chosen.
threads-about = Two programs in the same core at the same time can find out what the other does. The mode above is what holds now.
# A check box.
barrier = Barrier when the processor changes program
barrier-hint = Without it a hostile program can trick the processor into leaking from other programs and virtual machines. It cost 0.05 ms for each change on a slow AMD E2-9000e from 2017.
# The system's own code follows no guesses that programs taught the processor. Three buttons in a row; the third is state-off.
branches = Shield the system from programs (Spectre)
branches-all = From all programs
branches-guard = From foreign programs
branches-all-hint = No program can trick the processor into leaking the system's memory, not even one of Toren's own that was taken over. Each call to the system gets slower. The cost for whole programs is not measured.
branches-guard-hint = Linux and Windows programs and virtual machines cannot trick the processor into leaking the system's memory. Toren's own programs are trusted. Programs took 3 to 23 % longer on an Intel i5-3230M from 2013.
branches-guard-all = While the barrier when the processor changes program is off, this shields from all programs, and costs as much.
branches-off-hint = A hostile program may trick the processor into leaking the system's memory, with passwords and keys.
branches-itself-hint = The processor shields the system from all programs, and by its maker's word it costs hardly anything. So there is nothing to choose.
meltdown = Hide the system's memory (Meltdown)
meltdown-hint = Some processors let any program read the system's memory (Meltdown). Toren hides it where that is needed, and nothing can turn it off. A call to the system took 0.17 millionths of a second longer on an Intel i5-3230M.
buffers = Clear traces in the processor (MDS)
buffers-hint = Some processors keep traces of what was read, where other programs can find them (such as MDS, TSA). Toren clears them where that is needed, and nothing can turn it off. What it costs alone is not measured.
buffers-left-hint = Other programs can find traces in this processor. Toren can clear them only with newer microcode, which comes with a BIOS update from the computer's maker.
cards = Network cards that cannot be shielded
cards-all = Used
cards-shielded = Left out
cards-hint = Without it such a card is not used, so built-in Wi-Fi and cable may stop working. With it, whoever takes over the card may read and change everything. It costs no speed.
cards-restart = Saving restarts the network. Wi-Fi and cable are gone for some seconds, and downloads stop.
always-apart = Programs are kept apart
always-apart-hint = Each program has its own memory and reaches only what it has been given.
always-code = Code cannot be changed while it can run
always-code-hint = This holds for the system and for programs, so an attacker cannot simply write new code into them.
always-updates = Updates must be signed
always-updates-hint = A running Toren installs only updates with two valid signatures.
missing-lock = The screen cannot be locked
missing-lock-hint = Whoever sits down at a computer that is on reaches everything. Turn it off when you leave it.
missing-start = The start is not checked
missing-start-hint = Someone with the computer in hand can replace Toren before it starts, and so get your password.
missing-guesses = The processor's guesses (Spectre)
missing-guesses-hint = Toren stops the best known of these leaks, as Protections shows, but not all. Retbleed remains on AMD Zen 1 and Zen 2, and new ones keep being found.
missing-guesses-open = A protection against these leaks is off or missing on this computer, and Protections shows which. A hostile program may read from other programs and the system.
missing-threads = Two threads in one core
missing-threads-hint = On processors with two threads in each core, a program may find out what another does on the same core.

# For the pages Security and Network.
protection-saved = Saved. It applies now.
protection-starts = Saved. The network is starting again.
protection-saved-later = Saved. It applies from the next start.
protection-asks = Press Ctrl+Alt+Del and allow it there within two minutes. Until then nothing changes.
protection-not-allowed = It was not allowed in time, or something else was asked for. Nothing was changed.
protection-not-saved = The choice could not be saved. Try again.

# The page about what each app may do. The list itself is a window of the system.
permissions = App permissions
permissions-hint = Each program can be allowed to use the internet, your home network, sound and files, or not. What you change takes effect at once.
show-rights = Show all apps
show-rights-hint = What each program may do, in a window of its own
error-permissions = The window could not be opened. Try again.

# The page about updates (ADR-0058). It is also the button that opens it.
updates = Updates
updates-hint = Toren can ask GitHub once a day which version is the latest. It says nothing about you, but GitHub sees your address on the internet, as every website does.
updates-check = Look for updates by itself
updates-quiet = You hear nothing while you have the latest version. When there is a newer one, a line at the top of the desktop says so. If Toren could not look for 30 days, it says that too.
# "update get" is what the user types, in every language.
updates-install = Nothing is downloaded or installed by itself. To install a new version, open the terminal and type "update get". You approve it before anything is changed.
updates-no-key = This version of Toren has no key to check the answers with, so it asks nobody yet. Your choice is saved for the versions that can.
updates-not-saved = The choice could not be saved. Try again.

# The page about the driver that a device of this computer needs and that is not part of Toren. It is only there on such a computer.
drivers = Drivers
drivers-hint = A device in this computer needs a driver that is too large to come with Toren. Toren fetches it from Toren's own page on GitHub, and uses it only if it is exactly the one that this version of Toren knows.
# Headings: which device.
driver-graphics = Graphics card
driver-sound = Sound
driver-network = Network card
driver-other = Device
# How far it is.
driver-waits = The driver is about to be fetched.
driver-fetches = The driver is being fetched: { $done } of { $of } MB.
driver-starts = The driver is being started.
driver-runs = The driver is in use.
driver-off = The driver is not fetched, because you have turned that off. The device does not work without it.
driver-offline = The driver is fetched when the computer has a network.
driver-no-server = The driver could not be fetched from GitHub (code { $code }). Toren tries again by itself.
driver-wrong = What came from GitHub is not the driver that this version of Toren knows, so it is not used. Toren tries again later.
driver-no-space = The driver needs { $size } MB more free space on the disk where Toren has its files.
driver-no-memory = There is not enough free memory to start the driver. Toren tries again by itself.
driver-no-folder = Toren could not read or write its folder for drivers (code { $code }). Toren tries again by itself.
driver-failed = The driver has stopped too many times, so Toren does not start it again by itself.
driver-stopped-computer = The computer stopped or was turned off right after this driver was started, so Toren does not start it by itself. If you try again, save your work first.
driver-no-device = The computer cannot hand over the device to its driver safely. The command hwinfo in the terminal says why.
# A check box.
drivers-fetch = Fetch drivers from GitHub
drivers-fetch-hint = When you turn this off, nothing more is fetched. A driver that is already here is still used.
drivers-again = Try again
drivers-not-kept = The choice could not be saved. Try again.
drivers-no-answer = The service that fetches drivers does not answer.

### Linux programs know the user's time zone

Firefox and other apps from Flathub showed the time in UTC, whatever time zone was chosen. They get it now when they start (`/etc/localtime` and `/etc/timezone`). A web page can read it, as it can on other systems.
A change of the zone counts for a program the next time it starts.

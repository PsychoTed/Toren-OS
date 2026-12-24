# Keys for update files

`updater` trusts an update file (docs/INSTALLER.md, "Update files") that is signed with the key of
any `*.pub` file here, and no other. While there is none, it installs nothing.

The files are made by `tools/sign-update new-key`. Only the public half belongs here: the private
key stays on a USB stick that is never in a computer with a network.

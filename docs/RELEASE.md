# Making a release

A release is the ISO for people who want to try Toren, on GitHub's page [Releases](https://github.com/PsychoTed/Toren-OS/releases).
GitHub builds it from a commit on `main` ([release.yml](../.github/workflows/release.yml)), the owner tries that very file, and
then publishes it. It says nothing about updating an installed Toren: that takes a file signed with the owner's offline key
([INSTALLER.md](INSTALLER.md), "Update files"), and no key is ever on GitHub.

## 1. Prepare the version (an ordinary pull request)

```sh
make release-prepare VERSION=0.5
```

It collects `changelog.d/` into `CHANGELOG.md` and gives the system the version, which `ver` shows. Then write the summary in
`CHANGELOG.md`, between `## [0.5]` and the first `###`. It becomes the text of the release, so write it for people who have
never seen Toren. `tools/release-check.sh 0.5` says if something is missing. Merge the pull request, and wait until the
tests of `main` have passed.

## 2. Press the button

Actions > **release** > **Run workflow**, on `main`, with the version. If `main` has moved on since step 1, give the commit too.
The workflow refuses a commit that is not on `main`, is not prepared, or whose tests have not passed, and a version that exists.

It builds the ISO, installs it in QEMU by keyboard, starts what was installed, and makes a **draft** release. Only those who can write to
the repository see a draft.

## 3. Try it, then publish

Download the ISO from the draft and try it on real computers. If it is good: Edit > **Publish release**. GitHub makes the tag
`v0.5` on the commit that it was built from. If it is not: delete the draft, fix the fault, and press the button again with the new commit.
Nobody has seen the version, so it keeps its number.

## What is in it

|File|Why|
|-|-|
|`toren-os-<version>-x86_64.iso`|Toren. The licenses are on it, in `licenses/`|
|`SHA256SUMS.txt`|To check a download. It protects against a damaged file, not against somebody who can change the release|
|`licenses.txt`, `driver-vm-licenses.txt`, `x11-licenses.txt`|The same licenses, to read without the ISO. `tools/licenses.py` collects Toren's from what it is built with|
|`driver-vm-sources.tar`|The source of the Linux in the driver VM. The GPL asks for it beside the programs|
|`x11-sources.tar`|The source of the X server for apps (`tools/x11`)|
|`linux-apps-sources-*.tar`, `linux-apps-sources.txt`, `linux-apps-licenses.txt`|The source of Wine and of everything that comes with it, what each part was built from, and the licenses. Not in a release without Wine|

**Wine** comes with a release, unless the box "With Wine" is cleared: then the ISO is 480 MB smaller, and Windows programs need
Wine from the app library first. Whoever passes on Flathub's packages has to pass on the source of exactly those versions
([THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)), so the workflow collects it
([sources.py](../tools/app-bundle/sources.py)): about 1,750 archives and git commits from some 50 servers, each checked against the
checksum or commit in the manifest that the app or runtime carries. What a server does not give comes from the mirrors of
the runtime's own project, and an archive that they lack from those of
NixOS, Gentoo or MacPorts, all checked in the same way. If something still does not come, there is no release: try again, or
release without Wine. Only the source of Wine Mono and Wine Gecko has no checksum there, and is trusted because it comes from
WineHQ's own server. Every file is kept under GitHub's limit of 2 GiB.

**The ISO is not signed for Secure Boot** ([BOOT.md](BOOT.md)), so Secure Boot has to be off.

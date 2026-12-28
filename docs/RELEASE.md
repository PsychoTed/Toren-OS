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
|`licenses.txt`, `driver-vm-licenses.txt`|The same licenses, to read without the ISO. `tools/licenses.py` collects Toren's from what it is built with|
|`driver-vm-sources.tar`|The source of the Linux in the driver VM. The GPL asks for it beside the programs|

**Wine is not in a release yet.** The owner's own builds have it (`make iso`), and it shall come with Toren. But whoever
passes on Flathub's packages has to pass on the source of exactly those versions, which nothing collects yet
([THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)). When that is done, set `LINUX_APPS` in `release.yml`, and
let `tools/release-files.sh`, which now refuses such an ISO, add the source. Every file has to be under GitHub's limit of 2 GiB. The ISO is
196 MB without Wine, which adds about 480 MB.

**The ISO is not signed for Secure Boot** ([BOOT.md](BOOT.md)), so Secure Boot has to be off.

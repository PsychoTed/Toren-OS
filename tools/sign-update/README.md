# sign-update

Makes the key for Toren's update files, signs the files and checks them. Runs on Linux, Windows and
macOS. A running Toren installs only files that are signed with a key it was built to trust
([INSTALLER.md](../../docs/INSTALLER.md), "Update files").

**Who has the private key can put any system on every Toren that trusts it.** It belongs to one person, on a USB
stick, and is used only on a computer without a network. It never goes to GitHub, to a build machine, or to
whoever writes the code, person or AI ([ADR-0058](../../docs/adr/0058-updates-without-erasing-the-disk.md), section 5).

## Once: make the key

1. On an ordinary computer, build the tool: `cargo build --release` in this folder. Copy `target/release/sign-update` (`.exe` on Windows)
   to an empty USB stick.
2. Take a computer off the network (or start one from a Linux live stick), and keep it off until step 5. Open a terminal in the stick's folder:

   ```sh
   ./sign-update new-key toren.key toren.pub
   ```

3. The tool shows the key as 24 words. Write them on paper, and type three of them back. The paper is the backup: keep it
   somewhere else than the stick.
4. Choose a passphrase for the key file. Without it the stick alone is of no use to a thief.
5. Move **only `toren.pub`** to `user/updater/keys/` in the source tree, and commit it. The fingerprint that the tool showed
   is the one to compare with. From the next build on Toren trusts the key.

The first Toren with the key has to be installed the old way, from a stick ("Update Toren OS"). After that, update files work.

## For each release

1. `make update-file` in the source tree makes `build/toren.update.unsigned`. Copy it to the stick.
2. On the computer without a network:

   ```sh
   ./sign-update sign toren.key toren.update.unsigned toren.update
   ```

   It shows the version, the commit and the SHA-384 of the image before it asks for the passphrase. Compare them with what was to be
   released. It uses 1 GiB of memory for a few seconds.
3. `toren.update` may go anywhere. Put it in the top folder of a USB stick, put the stick in a computer that runs Toren, and type `update`.

`sign-update check toren.pub toren.update` says what a file holds and whether the signatures are right.

## The notice key

A second, weaker key lies on GitHub and signs a dated "this is the latest version" every day (ADR-0058, section 8). It cannot sign
an update. [notice.yml](../../.github/workflows/notice.yml) does it, and does nothing until the key is there:

1. On GitHub, Settings > Environments > New environment, with the name `notice`. Under "Deployment branches and tags" choose "Selected
   branches and tags" and add `main`, so that no other branch can use the key.
2. `./sign-update new-notice-key notice.secret notice.pub`, on any computer you trust.
3. In the same environment, "Add environment secret": the name is `TOREN_NOTICE_KEY`, and the value the line in `notice.secret`. Then delete that
   file. No copy is needed: a lost key is replaced by a new one in the next release.
4. Commit `notice.pub` to `user/updater/notice-keys/`. The next version of Toren trusts it.

Toren sees a release when it has the tag `v` and the version, and the signed file with the name `toren-x86_64.update`.

Every day, and when it is started by hand (Actions > notice > Run workflow), notice.yml also checks that the secret belongs to one of those files, and fails if not.

`sign-update sign-notice toren.pub OUT FILE...` is what GitHub runs, and `sign-update check-notice notice.pub FILE` says what a notice holds.

## If something is lost

| Lost | Do |
| --- | --- |
| The stick, but not the passphrase | `restore-key` on a new stick. The one who has the old one cannot use it without the passphrase, but plan for a new key |
| The passphrase | `restore-key toren.key toren.pub` with the words, and choose a new one |
| The words, but not the stick | Make a new key soon, and release its `.pub` in an update that the old key signs |
| Everything | Updates from a stick with "Update Toren OS" still work, and one with a new key makes update files work again |
| The words or the stick with its passphrase, to somebody else | They can sign updates. Remove the `.pub` file, release at once, and tell everybody |

To change keys, put the new `.pub` beside the old one, release that in an update signed with the old key, and sign with the new key from
then on. Remove the old `.pub` a release later. A Toren trusts the old key until it has installed an update without it: a stolen key
cannot be taken back from a distance.

## How the key is kept

The key is 32 random bytes from the operating system, and both key pairs (SLH-DSA-SHA2-256s and ML-DSA-87) are derived from them
([`user/toren-update`](../../user/toren-update/src/sign.rs)). The file holds them encrypted with
AES-256-GCM-SIV, under a key that Argon2id makes from the passphrase with 1 GiB of memory.

Exit status: 0 done, 1 error, 2 wrong usage. `--secret-stdin` is for tests.

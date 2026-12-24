# Releases

Encore updates itself from the latest published GitHub release (D24 in
[decisions.md](decisions.md)). **Publishing a draft ships it to every
Encore within 6 hours**, and an installed update can't be taken back from
the app. Check before you publish.

## Making one

1. Bump the version in `src-tauri/tauri.conf.json`, `Cargo.toml`,
   `src-tauri/Cargo.toml` and `package.json` (the release fails if they
   differ from the tag).
2. Write `.github/release-notes/v<version>.md`. The **What's new** and
   **Fixes** sections are what Encore shows in its update sheet, as plain
   bullets: keep each bullet one sentence or two. Its **Download** table
   names one file per system, as the last release's does, with a row for
   `Encore-<version>-1.x86_64.rpm` (Fedora 40+, other RPM distributions
   with glibc 2.35+).
3. Push the tag (`v0.5.0`). `release.yml` builds and signs every platform,
   self-tests each bundle, writes `latest.json` and attaches everything to a
   draft. A tag with a dash (`v0.5.0-rc.1`) becomes a pre-release, which
   the updater never offers: use one to try a release from GitHub by
   pointing a test build's `update-endpoint` at its
   `releases/download/<tag>/latest.json`.

## Before publishing

- The build jobs and their self-tests are green on all three systems.
- The run has no Sentry warnings ("debug files weren't uploaded", "source
  maps weren't uploaded"). If it has, the release still works, but its
  error reports have unreadable stacks: upload the files from the run's
  logs again by hand, or accept it for this release (D39).
- The draft has `latest.json`, the `.dmg`, `.app.tar.gz`, `-setup.exe`,
  `.msi`, `.deb`, `.rpm`, `.AppImage` and a `.sig` for each updater package.
  (The `release` job fails without the updater packages, and if a signature
  doesn't verify. The `.deb` and `.rpm` have no `.sig` there: Encore never
  installs them itself, and the Linux build job fails without them.)
- Install the new macOS, Windows and Linux builds over the previous release
  once, by hand, and play a song. On Linux that is the AppImage, the `.deb`
  (`sudo apt install ./…deb`) and the `.rpm` on Fedora (`sudo dnf install
  ./…rpm`).
- The notes read well, and say what users have to do (a Keychain prompt,
  Smart App Control, a moved setting).
- Anything that changes stored data (the database, settings, downloads)
  also opens what the previous version wrote: users can't go back.

Then publish, and make sure it is marked **Latest**: that is the release
`releases/latest/download/latest.json` points at.

## Pulling a bad release

The fix is a new release with a higher version, as soon as you can:
Encores that installed the bad one stay on it (there are no downgrades),
and the new one replaces it everywhere, including where it is downloaded
but not installed yet.

To stop it spreading until then, mark it a pre-release (or delete it), and
`releases/latest` falls back to the release before. What that does depends
on whether the one before has a `latest.json`:

- **It has one** (a version that updates itself, older than the bad one):
  Encore stops offering the bad version at its next check, and an Encore
  that downloaded it but hasn't installed it drops it then.
- **It has none** (the bad release is the first that updates itself): the
  check finds no manifest, which Encore treats as a failed check, so an
  Encore that already downloaded the bad version **still installs it** when
  it quits. Attach to the release before a `latest.json` naming that
  release's own version, `{"version": "0.4.0", "platforms": {}}`: Encore
  then finds nothing newer than itself and drops the staged copy. (It is
  never installed, so it needs no signatures.)

Either way, a staged copy on someone's computer is only dropped by a check
that answers with an older or no newer version.

## Secrets

The release workflow uses these Actions secrets, each given only to the
steps that need it:

- `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: the
  bundling step (see below).
- `ENCORE_SENTRY_DSN`, `ENCORE_SENTRY_FRONTEND_DSN`: the build steps, which
  build them into Encore (D39). Not secret in the strict sense (they can
  only send events), but kept out of the repository.
- `SENTRY_AUTH_TOKEN`: a Sentry organisation token for `nayhap`, for the
  two upload steps (debug files to `encore-core`, source maps to
  `encore-frontend`). It can upload and read release files, so treat it as
  a secret; replace it in Sentry and here if it leaks.

There is no `ENCORE_DISCORD_APP_ID` yet, so releases have no Discord
presence (D31).

## The macOS signing certificate

The Mac app is signed with a self-signed certificate, "Encore Signing"
(SHA-1 `89304A6BADCF314AC2C8BE11DDEA1C45B1AC94C7`, valid to 2046). It isn't
an Apple Developer ID, so Gatekeeper still warns on first launch. What it
does is give every release the same identity, so the permissions macOS
granted Encore (reading a browser's data, Full Disk Access) survive updates;
an ad-hoc build is known only by its own hash. `release.yml` imports it from
`MACOS_CERTIFICATE` (the `.p12`, base64) and `MACOS_CERTIFICATE_PASSWORD`
and fails if the app doesn't carry it. Keep a copy of the `.p12` and its
password outside GitHub. A new certificate is a new identity: users allow
access once more, and the hash in `release.yml` and here changes.

## The signing key

Updater packages are signed with a minisign key made with
`bun run tauri signer generate`. Its public half is
`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`; every Encore ever
shipped trusts only that key.

- The private key and its password are the Actions secrets
  `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`,
  given to the release bundling step and nothing else, and an offline copy is
  kept by the maintainer (on the release Mac: `~/.tauri/encore-updater.key`,
  password in the login Keychain), backed up somewhere that isn't GitHub.
- **Lost key:** no installed Encore can update again until users install a
  release with a new key by hand. Don't lose it.
- **Leaked key:** whoever has it can sign packages every Encore accepts, as
  long as they can also get a manifest in front of it. Make a new key,
  ship a release signed with the old key that carries the new public key,
  then retire the old one and change the secrets.
- Never commit either half of a private key, and never print the secrets
  in a workflow.

# Changelog

## v0.5.0 — 2026-12-14

On cli-common v0.57.0 and medical-common v0.6.21. README's "Upgrading to v0.5.0"
lists what scripts see.

**Breaking**

- **A command that nobody watches no longer waits for ever for the keychain.**
  Without a terminal it ends after 60 seconds with exit 3 (`key_not_read`). Do
  not run it again at once, since each run raises another dialog: answer the
  dialog, or run `modmed auth key` at the screen. `MODMED_KEYCHAIN_WAIT` sets
  another wait in seconds, `0` for none.
- A missing, unknown or malformed `--profile` has `error.reason`
  `profile_required`, `profile_unknown` or `profile_invalid`. Exit 2, as before.

**Changed**

- `auth-reset/v1` is the family's document: `entries_removed` and
  `ended_at_provider`. `sessions_removed`, the same count, is deprecated and goes
  at the next minor version. When the config does not read, the `remedy` says
  who signs in again is not known, and why.
- `records export --ndjson` without `--json` that fails before its stream begins
  prints its error document as stderr's last line, for medrec to read the
  reason.

## v0.4.0 — 2026-12-12

On cli-common v0.56.0 and medical-common v0.6.19 (from v0.33.4 and v0.6.9).
README's "Upgrading to v0.4.0" lists what scripts see.

**Breaking**

- `MODMED_PROFILE` is not read: every command that uses a sign-in needs
  `--profile`, and the others refuse it (exit 2).
- `profiles add` and `profiles remove` print `profile-change/v1`; adding a
  configured profile is exit 2.
- `auth status` and `patients list --status` return the keychain's error (exit
  1 or 5) when the vault's key was not given, is lost or is out of reach.
- `records export` ends incomplete and `documents download --all` stops, with
  exit 5, when a token cannot be renewed partway, whatever the reason. They
  skipped what was left and were exit 0.
- `error.reason` `key_not_read`, `keychain_unreachable` and
  `vault_key_unusable` for the keychain.
- `--version` adds the commit and the build time.

**New**

- `profiles rename` and `profiles leftovers`. What modmed keeps for a profile
  goes by its storage name, so a rename keeps the sign-ins.
- `auth key` and `auth reset`.

**Fixed**

- A sign-in stores nothing for a profile removed while its window was open, and
  its Chrome profile goes. The patient goes into the config before the session
  into the vault, and is taken out again when the session cannot be stored.
- A command that still runs with a sign-in that was removed stops at its next
  request (exit 3). A run keeps to the session it started with.
- Two commands that changed the config at once could lose one change.
- `auth login` asks the keychain for the vault's key before the window opens.

# Changelog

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

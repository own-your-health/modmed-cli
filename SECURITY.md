# Security

## Reporting a vulnerability in modmed

Report it privately through GitHub's private vulnerability reporting
(Security, Report a vulnerability) on
https://github.com/own-your-health/modmed-cli. Do not open a public issue, and do
not include a real record, patient detail, token or secret in the report.

## A flaw in ModMed's API

Report a flaw in ModMed's systems to ModMed, not here. ModMed's Certified
API Terms of Use (2.4) also ask to be told at once when credentials are lost
or stolen, or of any unauthorized use of the API.

## What modmed guarantees

- Credentials (the app's client id and secret, the patient's tokens) live
  only in modmed's vault: files encrypted with a key that is one item in the
  OS credential store under the service `piekstra.modmed`. They are never
  printed, logged, written to a file unencrypted, committed, or taken from
  the command line.
- modmed's own files (the config with each profile's patient ids, the
  vault, the directory cache) are owner-only and written whole. The config
  holds no secret. The first storage name written to it leaves a copy of the
  file as it was beside it, `config.json.before-storage-names` (owner-only),
  for going back to a release before.
- The client secret and the tokens go only to https hosts under ModMed's
  `fhir.ema-api.com` and `sso.ema.md`, checked on the parsed host before
  each sign-in and renewal; the `test` organization goes only to a server
  on this machine, with a client of its own.
- Every command that uses a sign-in names its profile, with no default, and
  each profile signs in in its own Chrome profile.
- A keychain dialog that is denied, or a keychain out of reach, stops `auth
  login` before its window opens, with nothing changed. `auth logout` and
  `profiles remove` delete by name and need no key; with the keychain out of
  reach or Chrome open on the profile, `profiles remove` changes nothing. `auth
  reset` removes every sign-in, the client credentials and the vault's key, for
  every `--config`. A command still running with a sign-in that was removed
  stops at its next request. No practice is told of a removal.
- A keychain dialog nobody answers: at a terminal the command waits for it;
  without one, it ends after 60 seconds with exit 3 (`key_not_read`), and
  `MODMED_KEYCHAIN_WAIT` sets another wait.
- modmed reads; it never writes to ModMed.
- The test suite and `make verify` never read the real Keychain or reach
  ModMed (`MODMED_KEYCHAIN_SERVICE` points them at an empty service, and
  their config points the directory at this machine).

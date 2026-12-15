# modmed — your records from a ModMed practice

`modmed` downloads your own health records from a practice that runs a
ModMed EHR (EMA, gGastro and ModMed's other systems) through ModMed's
Certified (ONC) FHIR API: conditions, medications, results, notes and their
files, visits, immunizations, care plans and the rest. It runs on your
computer and sends nothing anywhere else ([PRIVACY.md](PRIVACY.md)).

Unofficial; not affiliated with or endorsed by ModMed (Modernizing
Medicine, Inc.).

## Who it is for

Anyone with a patient portal account at a practice that runs a ModMed EHR.
`modmed orgs search` finds the practice in ModMed's public directory. There
is no shared app to sign in with: ModMed's terms keep an app's client id and
secret out of open source projects, so each household registers its own app
once (about 15 minutes of forms, then ModMed's review) and keeps the pair in
modmed's vault.

## Status

The sign-in, `records export` and `documents` are tested against
medical-common's mock server; ModMed has no sandbox for this API, so the
first real sign-in comes with a registered app. [docs/api.md](docs/api.md)
lists what is known only after it.

## Install

Pick the target (`aarch64-apple-darwin` for Apple Silicon,
`x86_64-apple-darwin` for an Intel Mac, `x86_64-unknown-linux-gnu`), check
the archive against its `.sha256`, then put `modmed` on your PATH:

```sh
t=aarch64-apple-darwin
u=https://github.com/own-your-health/modmed-cli/releases/latest/download/modmed-$t.tar.gz
curl -sSLO "$u" && curl -sSLO "$u.sha256"
shasum -a 256 -c "modmed-$t.tar.gz.sha256"    # on Linux: sha256sum -c
tar xzf "modmed-$t.tar.gz" && mkdir -p ~/.local/bin && mv modmed ~/.local/bin/
modmed self-update                            # later releases
```

From source: `make install`.

## Register your app (once)

[docs/registration.md](docs/registration.md) walks through ModMed's FHIR
vendor dashboard step by step, and `modmed registration` prints every value
to enter (`--json` for a program). In short: a developer account, then a
Patient app, Client-Confidential, PKCE S256, the 31 scopes modmed asks for,
and the redirect URL `https://piekstra.github.io/modmed-cli/callback`, a page
that passes the sign-in's answer to modmed on your computer (the dashboard
refuses `http://127.0.0.1`). Then "Request to Enable App" and wait for
ModMed's approval.

## Quick start

```sh
# The app's pair, from the dashboard (asks for each without echoing it),
# and the redirect page it was registered with.
modmed auth set-credential
modmed config set redirect_page https://piekstra.github.io/modmed-cli/callback

# One profile per patient portal account; find the practice; sign in.
modmed profiles add adult1
modmed orgs search dermatology springfield        # ModMed's directory, downloaded weekly
modmed auth login --profile adult1 --org <ID> --label adult1

# The records, as records-stream/v1 NDJSON, or filed by medrec.
modmed records export --profile adult1 --patient adult1 --ndjson > adult1.ndjson
medrec config set providers modmed                # until medrec lists modmed itself
medrec --profile <FOLDER> import --from modmed --from-profile adult1 --patient adult1 --person <WHO>
```

`auth login` opens the practice's patient portal sign-in in Chrome, in the
profile's own Chrome profile, so one account's cookies never sign in
another. Each practice is its own sign-in. Every command that uses a sign-in
needs `--profile`; there is no default, and no variable or setting picks one.
The other commands refuse it. `modmed info` and `modmed auth status
--profile <NAME>` say whether the app's client is stored.

### What needs a person

| Step | What the person does |
|---|---|
| Registration | Fills in the dashboard's two forms, and opens the email's verification link within 5 minutes |
| ModMed's review | Nothing; ModMed publishes no review time |
| `auth login` | Signs in on the practice's portal page with their own password and any code the portal sends, then approves the app's access |
| A new or upgraded `modmed` on macOS | Allows its first read of the vault's key in the Keychain dialog ("Always Allow") |

`records export`, `documents` and `api` need no one: modmed renews the
sign-in itself with the refresh token `offline_access` grants. ModMed does
not publish how long the tokens last; [docs/api.md](docs/api.md) records it
after the first real sign-in. When a renewal is refused, the error names
the `modmed auth login` command that signs the patient in again.

## Use

```sh
modmed patients list --profile adult1                               # who is signed in, where
modmed records export --profile adult1 --ndjson --patient adult1    # records-stream/v1 on stdout
modmed records export --profile adult1 --ndjson --since 2026-01-01  # dated records since then
modmed documents list --profile adult1                              # document-list/v1
modmed documents download --profile adult1 --all -o ~/Downloads/notes
modmed api --profile adult1 GET 'Condition?patient=<id>'            # one read, the raw answer
```

[medrec](https://github.com/own-your-health/medrec-cli) runs `modmed records
export --profile <NAME>` itself and files what it gets:

```sh
medrec --profile <FOLDER> import --from modmed --from-profile adult1 --patient adult1 --person <WHO>
```

`records export` reads the patient's record, then searches each type the
practice serves by patient, fetching each document's file right after it,
then reads the practitioners, organizations, locations and medications they
name. A search or read the practice refuses or fails, and a result a
search's answer says it left out, is listed in the stream's trailer as
skipped; the export stops only when the sign-in, the network or the output
fails. Every sign-in error ends with the `modmed` command that fixes it.

## Commands

| Command | Does |
|---|---|
| `modmed orgs refresh [--force]` | download ModMed's directories when the copy is a week old (`--force`: now) |
| `modmed orgs list [--state ST] [--limit N]`, `modmed orgs search <WORDS>` | the practices (`org-list/v1`); search: every word must match the name, id, subdomain, city, state or NPI |
| `modmed profiles list\|add\|rename\|remove\|leftovers` | the profiles, one per patient portal account, and what is kept that no profile has (`profile-list/v1`, `profile-change/v1`, `profile-leftovers/v1`, `profile-leftover-removed/v1`); `remove` takes its sign-ins and its browser profile, and asks first |
| `modmed auth set-credential [--test] [--overwrite]` | store the app's client id and secret (`--test`: a test server's) |
| `modmed auth login --profile <NAME> --org <ORG> [--label <WHO>] [--no-browser] [--timeout <MIN>]` | sign a patient in at a practice; waits up to `--timeout` minutes (default 10, at most 60), and fails before Chrome opens when the practice refuses the app (exit 3) |
| `modmed auth status --profile <NAME>` | what is stored (`auth-status/v1`), per environment and patient |
| `modmed auth logout --profile <NAME> [--patient <WHO>] [--org <ORG>] [--forget]` | remove sign-ins; `--forget`, once no other profile holds one, also the client credentials and the vault's key |
| `modmed auth key [--no-dialog] [--wait <SECONDS>]` | asks the keychain for the vault's key and says what it did (`auth-key/v1`); run it first after an install and answer its dialog with Always Allow |
| `modmed auth reset [--force]` | removes every sign-in, the client credentials and the vault's key, for every `--config`; asks first (`auth-reset/v1`, the family's: `entries_removed`, and `sessions_removed`, the same count, deprecated: it goes at the next minor version; `ended_at_provider: false`, since no practice is told; its `remedy` names `modmed auth set-credential` and then `modmed auth login --profile <NAME> --org <ORG>` for each profile of this config that listed patients, or one whose settings do not read; when the config does not read, it says who signs in again is not known, and why) |
| `modmed patients list --profile <NAME> [--status] [--org <ORG>]` | the profile's patients (`patient-list/v1`) |
| `modmed records export --profile <NAME> --ndjson\|-o <DIR> [--since <DATE>]` | the patient's records as `records-stream/v1`; `-o` for test servers only |
| `modmed documents list\|download --profile <NAME>` | the patient's documents (`documents/v1`) |
| `modmed api --profile <NAME> GET <PATH>` | one FHIR read as the patient |
| `modmed registration` | what to enter on ModMed's vendor dashboard to register your own app (`registration/v2`); `--test`: a test server's |
| `modmed config path\|show\|set\|unset` | `redirect_port` (default 7470), `redirect_page`, `test_fhir_base`, `directory_url` |
| `modmed self-update`, `modmed completions <SHELL>`, `modmed info` | the family's standard commands |

Every command takes `--json`, except `records export --ndjson`, whose output
is already the NDJSON stream.

| Exit code | When |
|---|---|
| 0 | ok |
| 1 | other errors. From the keychain, for every command but `auth key`: the vault's key is lost (`modmed auth reset`), or it was not given at a terminal: its dialog was denied there, or the keychain is locked; nothing is lost, so run the command again and allow it. While the dialog is open the command waits |
| 2 | usage, or no client stored (`no_client`) |
| 3 | no sign-in is stored, the practice ended or refused it, it was removed while the command ran, or what is stored does not read. `error.remedy` has the command. Also the vault's key not given because its dialog went unanswered: a read without a terminal that waited 60 seconds for its dialog (`MODMED_KEYCHAIN_WAIT` sets another wait in seconds, `0` for none; do not run it again at once, since each run raises another dialog: answer it, or run `modmed auth key` once), `profiles leftovers` with `--no-dialog` or `--wait`, and `auth key` whenever it did not get the key (a denied dialog, `--no-dialog` when one is needed, `--wait` ran out) |
| 4 | not found |
| 5 | the practice or the network failed, partway through an export or `documents download --all` too; the keychain is out of reach (`error.reason` is `keychain_unreachable`: the process outlived its login session, or runs with another HOME); or another modmed held the lock on the stored sign-ins for too long |
| 6 | a command that asks first (`auth reset`, `profiles remove`, `profiles leftovers --remove`) without a terminal to ask on and without `--force` |

A key that was not given has `error.reason` `key_not_read`, whatever the exit
code: exit 1 at a terminal, exit 3 without one past its wait, and exit 3 from
`auth key` always (cli-common's `auth key` contract, DESIGN.md §1.4). A script
that must tell "allow the keychain's dialog" from "sign in again" reads
`error.reason`.

`records export --ndjson` that fails before its stream begins, without
`--json`, prints the error line, then its `--json` error document as the last
line of stderr, so medrec reads why; stdout stays empty. `--ndjson` with
`--json` is refused (exit 2), with its document on stdout as `--json` asks,
since no stream begins.

With `--json`, an error's `reason` names a cause a caller may answer
differently. The ones modmed sets itself:

| Reason | Exit | When |
|---|---|---|
| `no_client` | 2 | no client id and secret stored for the registration the practice needs, before any request |
| `client_not_found` | 3 | `auth login`, before Chrome opens: the practice's sign-in knows no client with the stored client id, as before ModMed approves the app |
| `client_disabled` | 3 | `auth login`, before Chrome opens: the practice's sign-in has the app disabled |
| `redirect_refused` | 3 | `auth login`, before Chrome opens: the redirect sent is not the app's Redirect URL |
| `sign_in_refused` | 3 | `auth login`, before Chrome opens: any other refusal, its message quoted without the client id |

`no_client` means nothing is stored; the four exit 3 reasons mean a client is
stored and the practice refused it. [docs/api.md](docs/api.md#what-the-sign-in-refuses-before-any-page)
has ModMed's answers behind them.

## Profiles

What modmed keeps for a profile is its sign-ins, the vault entries `<storage
name>/<organization>/<patient>`, and its Chrome profile. The client credentials
are every profile's (`_client/<registration>`).

A storage name is a profile's own and never changes: the name the profile was
added with, or for one added since `profiles rename` came, that name and 16
random hex digits (`storage_name` in the config). So a rename keeps the
sign-ins, and a profile removed and added again, or a config made anew, starts
signed out. `profiles leftovers` lists what is kept that no profile in this
config has, and `--remove <STORAGE_NAME>` deletes one after asking.

`medrec refresh` finds a source's login by the profile's name. After a rename,
bind the source again: `medrec --profile <FOLDER> refresh add --source <ID>
--provider-profile <NEW NAME>`.

### Upgrading to v0.5.0

To v0.5.0 (cli-common v0.57.0, medical-common v0.6.21), nothing to do for
sign-ins or the client credentials. Scripts change where they relied on one of
these:

- `auth-reset/v1` counts what went as `entries_removed`, with
  `ended_at_provider: false`. `sessions_removed`, the same count, is still there
  and deprecated: it goes at the next minor version. When the config does not
  read, its `remedy` says that who signs in again is not known, and why.
- A command that nobody watches no longer waits for ever for the keychain:
  without a terminal it ends after 60 seconds with exit 3 (`key_not_read`).
  `MODMED_KEYCHAIN_WAIT` sets another wait in seconds, `0` for none. At a
  terminal nothing changes.
- A missing, unknown or malformed `--profile` has a reason in the JSON error:
  `profile_required`, `profile_unknown`, `profile_invalid`. Exit 2, as before.
- `records export --ndjson` without `--json` that fails before its stream begins
  ends stderr with its error document.

Going back to v0.4.0 needs nothing: the config and the vault are as v0.4.0 left
them.

### Upgrading to v0.4.0

Nothing to do for sign-ins or the client credentials. Scripts change where they
relied on one of these:

- `MODMED_PROFILE` is not read. Pass `--profile`.
- `profiles add` and `profiles remove` print `profile-change/v1` (they printed
  `profile-add/v1` and `profile-remove/v1`). Adding a configured profile is exit
  2 (it was 0).
- `auth status` and `patients list --status` return the keychain's error, exit
  1 or 5, when the vault's key was not given, is lost or is out of reach. They
  were exit 0, each sign-in with an `error`. A damaged sign-in, or one a newer
  modmed stored, is still its own row's `error`.
- `records export` ends incomplete and `documents download --all` stops, both
  with exit 5, when the token cannot be renewed partway for another reason than
  a refusal (a server error, no connection). They skipped what was left and were
  exit 0.
- A keychain out of reach is exit 5, `keychain_unreachable`; a lost vault key
  is `vault_key_unusable`.
- `modmed --version` adds the commit and the build time after the number;
  `modmed -V` prints the number alone.

Going back to v0.3.1 works until a profile is added or renamed. After that
v0.3.1 refuses the config (exit 1, "was written by a newer version") and changes
nothing. Before going back, remove each profile added since and rename each
renamed one back, with this release.

## Build

```sh
make install    # cargo install --locked, then signs the binary (macOS)
make verify     # what CI runs
make mock       # a mock practice and directory to try it against (CONTRIBUTING.md)
```

## License

Copyright (C) 2026 Caleb Piekstra. Licensed under the GNU Affero General Public License, version 3 only (AGPL-3.0-only); see LICENSE. Releases up to and including v0.3.1 were published under MIT OR Apache-2.0.

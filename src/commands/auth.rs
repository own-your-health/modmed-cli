//! `modmed auth set-credential|login|status|logout|key|reset`.

use std::io::IsTerminal;
use std::time::Duration;

use pk_cli_auth::oauth::OAuthClient;
use pk_cli_auth::profile::{browser_signin, store_signin};
use pk_cli_auth::{AuthLogin, AuthMethod, AuthStatus};
use pk_cli_config::profile::StoredProfile;
use pk_cli_core::transport::{HttpRequest, Transport};
use pk_cli_core::{block_on, output, CliError, Reason};
use pk_cli_secrets::Secret;
use pk_med_fhir::FhirClient;
use pk_med_smart::{
    begin, discover, LaunchRequest, ProfileSessions, SessionStore, SmartApp, SmartSession,
};
use serde_json::{json, Value};

use super::{rfc3339, transport, Ctx, BIN};
use crate::cli::{AuthCmd, LoginArgs, LogoutArgs, SetCredentialArgs, LOGIN_TIMEOUT};
use crate::config::Config;
use crate::credentials::{self, client_entry, ClientCredentials};
use crate::modmed::{self, Address, Environment, ModMedQuirks, Refusal};
use crate::orgs::Org;
use crate::registration::{DASHBOARD, REDIRECT_PAGE};
use crate::session::{client_auth, now, Context};

/// The command; `Ok` with the exit code to end with: a report's own (`auth
/// key`), else 0.
pub fn run(ctx: &Ctx, cmd: &AuthCmd) -> Result<i32, CliError> {
    let done = match cmd {
        AuthCmd::Key(args) => return key(ctx, args),
        AuthCmd::SetCredential(args) => set_credential(ctx, args),
        AuthCmd::Login(args) => login(ctx, args),
        AuthCmd::Status => status(ctx),
        AuthCmd::Logout(args) => logout(ctx, args),
        AuthCmd::Reset { force } => reset(ctx, *force),
    };
    done.map(|()| 0)
}

/// `auth key`: a lost key names `auth reset`, as every other read of the vault
/// does. Its report is printed here, and its exit code returned for `main` to
/// end with: an error returned as well would print a second document.
fn key(ctx: &Ctx, args: &pk_cli_auth::key::KeyArgs) -> Result<i32, CliError> {
    let check = ctx.vault.check_key(args)?.map_failure(super::lost_key);
    Ok(check.emit(ctx.json()))
}

/// What `auth reset` asks: every --config shares the vault.
pub fn reset_question() -> String {
    format!(
        "Remove every sign-in and client credential in {BIN}'s vault, and the vault's key? Every \
         --config shares the vault. No practice is told. You store the client and sign each \
         patient in again yourself after"
    )
}

/// `auth reset`: every entry in the vault and the vault's key, whichever
/// `--config` they are of. For a vault key that is lost; the profiles and the
/// patients they list stay. Asks on a terminal and needs `--force` otherwise
/// (exit 6), decided before the vault is opened.
fn reset(ctx: &Ctx, force: bool) -> Result<(), CliError> {
    let what = "remove every --config's sign-ins, the client credentials and the vault's key";
    pk_cli_core::confirm::require_confirmable(force, ctx.common.interactive(), what)?;
    if !force {
        pk_cli_core::confirm::confirm(force, &reset_question())?;
    }
    let v = reset_done(ctx)?;
    output::emit(ctx.json(), "auth-reset", v, |v| {
        println!("{}", reset_text(v))
    });
    Ok(())
}

/// The reset itself, once asked, and its `auth-reset/v1` document.
pub fn reset_done(ctx: &Ctx) -> Result<Value, CliError> {
    let removed = ctx.lock.forget(|| ctx.vault.clear())?;
    // The profiles of this config that listed patients: each signs in again,
    // after the client is stored again. One whose settings do not read may
    // have listed patients: it is named too.
    let again: Result<Vec<String>, CliError> = ctx.configured().map(|profiles| {
        profiles
            .names()
            .filter(|n| {
                profiles
                    .settings::<crate::config::ProfileSettings>(n)
                    .map_or(true, |s| !s.grants.is_empty())
            })
            .map(|n| format!("`{BIN} auth login --profile {n} --org <ORG>`"))
            .collect()
    });
    // The family's `auth-reset/v1` (cli-common DESIGN §2.5): `entries_removed`.
    // `sessions_removed` is v0.4's name for the count, deprecated, and goes at
    // the next minor.
    let mut v = json!({
        "entries_removed": removed,
        "sessions_removed": removed,
        "ended_at_provider": false,
    });
    v["remedy"] = match again {
        Ok(again) if again.is_empty() => {
            format!("store the client again: `{BIN} auth set-credential`").into()
        }
        Ok(again) => format!(
            "store the client again with `{BIN} auth set-credential`, then sign in again: {}",
            again.join(", ")
        )
        .into(),
        // Who signed in is not known: the remedy says so, and why.
        Err(e) => format!(
            "store the client again with `{BIN} auth set-credential`, then sign in again with \
             `{BIN} auth login --profile <NAME> --org <ORG>` for each profile that listed \
             patients; which ones is not known, since this config did not read: {e}"
        )
        .into(),
    };
    Ok(v)
}

/// What `auth reset` prints without `--json`: the count, then the remedy.
pub fn reset_text(v: &Value) -> String {
    let mut text = format!(
        "Removed {} stored secret(s) and the vault's key.",
        v["entries_removed"]
    );
    if let Some(r) = v["remedy"].as_str() {
        text.push('\n');
        text.push_str(&capitalised(r));
    }
    text
}

/// `s` with its first letter upper case, whatever its width in bytes.
pub fn capitalised(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn set_credential(ctx: &Ctx, args: &SetCredentialArgs) -> Result<(), CliError> {
    let done = store_credential(ctx, args)?;
    output::emit(ctx.json(), "client-credential", done.clone(), |_| {
        println!(
            "Stored the {} client id and secret in modmed's vault.",
            done["environment"].as_str().unwrap_or_default()
        )
    });
    Ok(())
}

fn store_credential(ctx: &Ctx, args: &SetCredentialArgs) -> Result<Value, CliError> {
    if args.source.stdin && args.source.from_env.is_some() {
        return Err(CliError::Usage(
            "pass exactly one of --stdin or --from-env".into(),
        ));
    }
    let environment = environment_of(args);
    let interactive =
        !args.source.stdin && args.source.from_env.is_none() && std::io::stdin().is_terminal();
    // Input that comes from a flag or a pipe is checked before the Keychain
    // is opened; a prompt waits until the refusal below, so nobody types a
    // secret only to have it turned away.
    let piped = if interactive {
        None
    } else {
        Some(read_piped(args)?)
    };
    store_pair(ctx, environment, args.overwrite, piped)
}

/// The registration `--test` picks: a test server's, else ModMed's.
fn environment_of(args: &SetCredentialArgs) -> Environment {
    if args.test {
        Environment::Test
    } else {
        Environment::Production
    }
}

/// Stores `piped`, or the pair the prompts ask for when there is none,
/// unless a client is stored for the environment and `overwrite` is not
/// given. `client-credential/v1`'s payload: `environment`, `stored`, and
/// the `vault_entry` it is stored as.
pub fn store_pair(
    ctx: &Ctx,
    environment: Environment,
    overwrite: bool,
    piped: Option<ClientCredentials>,
) -> Result<Value, CliError> {
    if !overwrite && credentials::read_client(&ctx.vault, environment)?.is_some() {
        return Err(CliError::ConfirmationRequired(format!(
            "a {} client is already stored",
            environment.as_str()
        ))
        .with_remedy("pass --overwrite to replace it"));
    }
    let client = match piped {
        Some(client) => client,
        None => prompt_client()?,
    };
    credentials::store_client(&ctx.vault, environment, &client)?;
    Ok(json!({
        "environment": environment.as_str(),
        "stored": true,
        "vault_entry": client_entry(environment),
    }))
}

/// The id and secret at two prompts that do not echo.
fn prompt_client() -> Result<ClientCredentials, CliError> {
    let id = Secret::prompt("ModMed client id (not echoed)")?;
    let secret = Secret::prompt("ModMed client secret (not echoed)")?;
    ClientCredentials::new(id.expose(), secret.expose())
}

/// The pair from `--stdin`, `--from-env`, or stdin when it is not a terminal.
fn read_piped(args: &SetCredentialArgs) -> Result<ClientCredentials, CliError> {
    let pair = if args.source.stdin || args.source.from_env.is_some() {
        args.source.read(None)?
    } else {
        pk_cli_secrets::read_stdin()?
    };
    ClientCredentials::parse_pair(&pair)
}

/// A label names a person in this household (`adult1`), never read from a
/// record: short, printable, no spaces.
fn check_label(label: &str) -> Result<(), CliError> {
    let ok = !label.is_empty()
        && label.len() <= 40
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if ok {
        Ok(())
    } else {
        Err(CliError::Usage(
            "a label is up to 40 letters, digits, `-`, `_` or `.` (`adult1`, `child1`)".into(),
        ))
    }
}

/// What a sign-in that ends without one says to do: the same command again,
/// for the same profile, organization and label.
fn login_again(
    profile: &pk_cli_config::profile::ProfileName,
    org: &Org,
    args: &LoginArgs,
) -> String {
    let mut command = format!("{BIN} auth login --profile {profile} --org {}", org.id);
    if let Some(label) = &args.label {
        command.push_str(&format!(" --label {label}"));
    }
    if args.no_browser {
        command.push_str(" --no-browser");
    }
    if args.timeout != LOGIN_TIMEOUT {
        command.push_str(&format!(" --timeout {}", args.timeout));
    }
    format!("run `{command}` again")
}

/// An error keeps the remedy it came with, and gets `again` otherwise.
fn or_again(e: CliError, again: &str) -> CliError {
    if e.remedy().is_some() {
        e
    } else {
        e.with_remedy(again)
    }
}

fn login(ctx: &Ctx, args: &LoginArgs) -> Result<(), CliError> {
    if let Some(label) = &args.label {
        check_label(label)?;
    }
    if args.timeout == 0 || args.timeout > 60 {
        return Err(CliError::Usage("--timeout is from 1 to 60 minutes".into()));
    }
    if args.org.trim().is_empty() {
        return Err(
            CliError::Usage("--org is empty".into()).with_remedy(format!(
                "find the practice with `{BIN} orgs search <WORDS>`"
            )),
        );
    }
    let config = ctx.config()?;
    let (signing_in, settings) = ctx.profile()?;
    let profile = signing_in.name().clone();
    let org = ctx.resolve_org(&config, &args.org)?;
    let environment = Environment::of_org(&org.id);
    modmed::require(environment, Address::Fhir, &org.fhir_base)?;
    let client = ctx.client(environment)?;
    let t = transport()?;
    let smart = block_on(discover(
        &t,
        &org.fhir_base,
        &ModMedQuirks,
        BIN,
        env!("CARGO_PKG_VERSION"),
    ))?;
    // The secret goes to the token endpoint the practice names; it too must
    // be ModMed's, or for the test organization this machine's.
    modmed::require(environment, Address::Auth, &smart.authorization_endpoint)?;
    modmed::require(environment, Address::Auth, &smart.token_endpoint)?;
    // Before anyone signs in for a session that could not be stored: the lock,
    // the profile, the vault's key, and an entry a newer modmed stored, which
    // this one must not replace.
    ctx.lock.before_signin()?;
    let sessions = ctx.sessions(&signing_in);
    sessions.before_signin()?;
    for c in settings.grants.iter().filter(|c| c.organization == org.id) {
        sessions.held(&c.account()).map_err(super::lost_key)?;
    }
    let mut app = SmartApp::new(
        BIN,
        client_auth(&client),
        if ctx.any_port && config.redirect_page.is_none() {
            Vec::new()
        } else {
            vec![config.redirect_port()]
        },
    );
    if let Some(page) = &config.redirect_page {
        app = app.redirect_uri(page.clone());
    }
    let pending = begin(
        &app,
        LaunchRequest {
            config: &smart,
            fhir_base: &org.fhir_base,
            aud: Some(org.aud()),
            scopes: modmed::scopes(),
            quirks: &ModMedQuirks,
        },
    )?;
    let again = login_again(&profile, &org, args);
    ctx.note(format!("Checking {}'s sign-in.", org.name));
    if let Some(e) = refused(pending.url(), &org, &config, &client, &again) {
        return Err(e);
    }
    let sign_in = || -> Result<(SmartSession, Context), CliError> {
        // Chrome in the profile's own browser profile, so one portal account's
        // cookies never sign in another. The authorize step is the practice's
        // own sign-in, so no page opens before it.
        let window = if args.no_browser {
            None
        } else {
            match (ctx.window)(&signing_in, pending.url()) {
                Ok(window) => Some(window),
                Err(e) => {
                    eprintln!("error: Chrome did not open: {e}");
                    eprintln!(
                        "warning: any other browser shares its cookies across modmed's profiles: sign \
                         out of the practice's patient portal there first, or it may sign in another \
                         profile's account"
                    );
                    None
                }
            }
        };
        if window.is_some() {
            ctx.note(format!(
                "Signing in to {} in Chrome (profile {profile}); waiting for it to finish.",
                org.name
            ));
        } else {
            ctx.note(format!(
                "Open this address in a browser and sign in to the patient portal of {}:",
                org.name
            ));
            eprintln!("{}", pending.url());
        }
        let code = pending
            .wait_for_code(Duration::from_secs(args.timeout * 60), |reason| {
                ctx.note(format!(
                    "{reason}. Still waiting; press Ctrl-C to start again."
                ))
            })
            .map_err(|e| or_again(e, &again))?;
        // Chrome quits, writing the cookies it received to the profile's
        // browser profile.
        drop(window);
        let oauth = OAuthClient::new(t.clone(), BIN, env!("CARGO_PKG_VERSION"));
        let session =
            block_on(pending.exchange(&oauth, &client_auth(&client), &code, &org.id, now()))
                .map_err(|e| or_again(e, &again))?;
        if session.patient.as_deref().is_none_or(str::is_empty) {
            return Err(CliError::Upstream(
                "the practice's token answer named no patient (the launch/patient context); nothing was stored"
                    .into(),
            ));
        }
        if !session.renewable() {
            ctx.note(
                "warning: the practice granted no refresh token, so this sign-in lasts only as long as its token; `auth status` shows when it ends",
            );
        }
        let context = Context::from_session(
            &session,
            (!org.is_test()).then(|| org.name.clone()),
            args.label.clone(),
            rfc3339(now()),
        );
        Ok((session, context))
    };
    // The window's browser profile goes when the profile went meanwhile; nothing
    // is stored then.
    let load = || ctx.configured();
    let (session, context) = if args.no_browser {
        let signed_in = sign_in()?;
        store_signin(&ctx.lock, load, &signing_in, |_| {
            keep(ctx, &sessions, &signing_in, signed_in)
        })?
    } else {
        browser_signin(
            &ctx.lock,
            load,
            &signing_in,
            sign_in,
            |_, signed_in| keep(ctx, &sessions, &signing_in, signed_in),
            &ctx.browser_profiles.forget,
        )?
    };
    let verified = verify(&t, &session, &context.id);
    if !verified {
        ctx.note(format!(
            "Signed in, but reading the patient's Patient record failed; `{BIN} auth status --profile {profile}` shows the sign-in."
        ));
    }
    let mut v = AuthLogin::stored(verified).to_json();
    v["profile"] = profile.as_str().into();
    v["organization"] = serde_json::to_value(org.organization()).unwrap_or_default();
    v["patient"] = serde_json::to_value(context.patient_context()).unwrap_or_default();
    v["renewable"] = session.renewable().into();
    output::emit(ctx.json(), "auth-login", v, |_| {
        println!(
            "Signed in patient {} at {} ({}) in profile {profile}.",
            context.display(),
            org.name,
            org.id
        )
    });
    Ok(())
}

/// The grant into the config, then the session into the vault, with the lock
/// held and the profile still configured. The grant goes first: it names the vault
/// entry, so whatever is stored can be found and removed without the vault's key.
/// When the session cannot be stored the profile lists what it listed before.
fn keep(
    ctx: &Ctx,
    sessions: &ProfileSessions<'_>,
    profile: &StoredProfile,
    (session, context): (SmartSession, Context),
) -> Result<(SmartSession, Context), CliError> {
    let before = ctx.current(profile)?.map(|(_, s)| s).unwrap_or_default();
    let before = before.find(&context).cloned();
    ctx.update_settings(profile, |s| s.upsert(context.clone()))?;
    let Err(failed) = sessions.save(&session).map_err(super::lost_key) else {
        return Ok((session, context));
    };
    let back = ctx.update_settings(profile, |s| {
        s.remove(&context.organization, &context.id);
        if let Some(before) = before {
            s.upsert(before);
        }
    });
    Err(match back {
        Ok(()) => failed,
        Err(e) => failed.with_note(format_args!(
            "the profile lists the patient all the same, since the config could not be put back: {e}"
        )),
    })
}

/// How long the pre-check waits for the practice's sign-in to answer
/// before leaving it to the browser.
const PRE_CHECK_TIMEOUT: Duration = Duration::from_secs(15);

/// The practice's sign-in asked once, before any window opens, whether it
/// refuses the request itself ([`modmed::refusal`]): an app ModMed has not
/// approved, or a redirect that is not the app's, would otherwise leave
/// Chrome on an error page for the whole timeout. An answer that is no
/// refusal, or none within [`PRE_CHECK_TIMEOUT`], leaves it to the
/// browser. The address carries the client id, so it is never printed
/// here.
fn refused(
    url: &str,
    org: &Org,
    config: &Config,
    client: &ClientCredentials,
    again: &str,
) -> Option<CliError> {
    // The shared transport's contract (no redirects followed, no cookies,
    // no default headers) with the shorter timeout. A redirect followed
    // here would hand modmed's own listener a code the browser never saw.
    let t = reqwest::blocking::Client::builder()
        .timeout(PRE_CHECK_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()
        .map(pk_cli_http::BlockingTransport::with_client)?;
    let request = HttpRequest::get(url).user_agent(BIN, env!("CARGO_PKG_VERSION"));
    let answer = block_on(t.send(request)).ok()?;
    let refusal = modmed::refusal(answer.status, &answer.body)?;
    let name = &org.name;
    let approved = format!(
        "ModMed's dashboard ({DASHBOARD}) lists the app as \"Pending for Approval\" until ModMed approves it"
    );
    let error = match &refusal {
        Refusal::ClientNotFound => CliError::Auth(format!(
            "{name}'s sign-in knows no client with the stored client id (\"Client not found.\"), so it shows no sign-in page"
        ))
        .with_remedy(format!(
            "{approved}; once it has, {again}. If it already has, store the app's client id and secret again with `{BIN} auth set-credential`"
        )),
        Refusal::ClientDisabled => CliError::Auth(format!(
            "{name}'s sign-in has the app disabled (\"Client disabled.\")"
        ))
        .with_remedy(format!("{approved}; once it has, {again}")),
        Refusal::RedirectUri => {
            let sent = config.redirect_uri();
            CliError::Auth(format!(
                "{name}'s sign-in refused the redirect address {sent} (\"Invalid parameter: redirect_uri\"): it is not the app's Redirect URL"
            ))
            .with_remedy(match &config.redirect_page {
                None => format!(
                    "point modmed at the page the app registers with `{BIN} config set redirect_page {REDIRECT_PAGE}`, then {again}"
                ),
                Some(_) => format!(
                    "set it to the app's Redirect URL on ModMed's dashboard with `{BIN} config set redirect_page <URL>`, then {again}"
                ),
            })
        }
        Refusal::Other(message) => CliError::Auth(format!(
            "{name}'s sign-in refused the request before any sign-in page: \"{}\"",
            modmed::quoted(message, &client.client_id)
        ))
        .with_remedy(format!(
            "check the app's settings on ModMed's dashboard ({DASHBOARD}) against that message, then {again}"
        )),
    };
    Some(error.because(Reason::Provider(refusal.slug())))
}

/// One read of the patient's own Patient record, kept nowhere: whether the
/// new sign-in works.
fn verify(t: &pk_cli_http::BlockingTransport, session: &SmartSession, patient: &str) -> bool {
    FhirClient::new(t, &session.fhir_base, BIN, env!("CARGO_PKG_VERSION"))
        .map(|c| c.bearer(session.bearer()))
        .and_then(|c| block_on(c.read("Patient", patient)))
        .is_ok()
}

/// `auth-status/v1` with `profile`, medical-common's `clients` (one row per
/// registration, from the vault's file names; a vault directory that
/// cannot be read fails the command) and `patients` rows. A sign-in that
/// cannot be read is its patient row's `error`, not the command's failure.
pub fn status_of(ctx: &Ctx) -> Result<(AuthStatus, Value), CliError> {
    let config = ctx.config()?;
    let (signed_in, settings) = ctx.profile()?;
    let profile = signed_in.name().clone();
    let sessions = ctx.sessions(&signed_in);
    let clients = crate::registration::client_statuses(&ctx.vault, &config)?;
    let any_client = clients.iter().any(|c| c.configured);
    let mut rows = Vec::new();
    let mut any_stored = false;
    let mut any_usable = false;
    for c in &settings.grants {
        let mut row = serde_json::to_value(c.patient_context()).unwrap_or_default();
        let session = match sessions.load(&c.account()) {
            Ok(session) => session,
            // The keychain did not give the key, or it is lost: no sign-in
            // reads, and none is signed out.
            Err(e) if !super::of_one_entry(&e) => return Err(super::lost_key(e)),
            Err(e) => {
                let e = super::sign_in_again(e, &profile, c);
                row["error"] = e.message().into();
                if let Some(remedy) = e.remedy() {
                    row["remedy"] = remedy.into();
                }
                None
            }
        };
        let usable = session.as_ref().is_some_and(|s| {
            (s.refused_at.is_none() && !s.tokens.is_expired(now(), 0)) || s.renewable()
        });
        any_stored |= session.is_some();
        any_usable |= usable;
        row["credential_in_keychain"] = session.is_some().into();
        row["usable"] = usable.into();
        row["renewable"] = session.as_ref().is_some_and(SmartSession::renewable).into();
        if let Some(at) = session.as_ref().and_then(|s| s.tokens.expires_at_rfc3339()) {
            row["token_expires_at"] = at.into();
        }
        rows.push(row);
    }
    let mut status = AuthStatus::new(true, any_usable, AuthMethod::BrowserSession);
    status.credential_in_keychain = Some(any_stored || any_client);
    status.session_valid = Some(any_usable);
    let mut v = status.to_json();
    v["profile"] = profile.as_str().into();
    v["patients"] = Value::Array(rows);
    let v = pk_med_smart::with_clients(&v, &clients)?;
    Ok((status, v))
}

fn status(ctx: &Ctx) -> Result<(), CliError> {
    let (status, v) = status_of(ctx)?;
    let rows = v["patients"].as_array().cloned().unwrap_or_default();
    if ctx.json() {
        output::json(&v);
    } else {
        println!(
            "Profile:       {}",
            v["profile"].as_str().unwrap_or_default()
        );
        status.render();
        let config = ctx.config()?;
        let statuses = crate::registration::client_statuses(&ctx.vault, &config)?;
        for (environment, status) in Environment::ALL.into_iter().zip(&statuses) {
            let reg = crate::registration::registration(environment, &config);
            println!("{}", status.text(&reg));
        }
        if rows.is_empty() {
            println!(
                "Patients:      none signed in (`modmed auth login --profile {} --org <ORG> --label <WHO>`)",
                v["profile"].as_str().unwrap_or_default()
            );
        } else {
            println!();
            let view: Vec<Value> = rows
                .iter()
                .map(|r| {
                    json!({
                        "patient": r["label"].as_str().unwrap_or(r["id"].as_str().unwrap_or_default()),
                        "organization": r["organization"],
                        "relationship": r["relationship"],
                        "usable": r["usable"],
                        "renewable": r["renewable"],
                        "token_expires": r["token_expires_at"],
                        "error": r["error"],
                        "remedy": r["remedy"],
                    })
                })
                .collect();
            output::table(&view);
        }
    }
    Ok(())
}

fn logout(ctx: &Ctx, args: &LogoutArgs) -> Result<(), CliError> {
    let done = signed_out(ctx, args)?;
    output::emit(ctx.json(), "auth-logout", done.clone(), |v| {
        let patients = v["signed_out"].as_array().map_or(0, Vec::len);
        let profile = v["profile"].as_str().unwrap_or_default();
        let kept: Vec<&str> = v["shared_kept_for"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let forgot = if !args.forget {
            String::new()
        } else if kept.is_empty() {
            "; removed the client credentials".into()
        } else {
            format!(
                "; kept the client credentials, which profile(s) {} still use",
                kept.join(", ")
            )
        };
        println!("Signed out {patients} patient(s) of profile {profile}{forgot}.");
    });
    Ok(())
}

/// Signs the profile's chosen patients out. With `--forget`, and only when
/// no other profile holds a sign-in, also removes what every profile
/// shares: the client pairs, and the vault's key once the vault is empty.
///
/// `auth-logout/v1`'s payload: `profile`; `removed`, the vault entries
/// deleted; `signed_out`, the patients' labels; `shared_kept_for`, the
/// other profiles whose sign-ins kept the shared items; `vault_cleared`.
fn signed_out(ctx: &Ctx, args: &LogoutArgs) -> Result<Value, CliError> {
    let (signed_in, settings) = ctx.profile()?;
    let profile = signed_in.name().clone();
    let org = args
        .who
        .org
        .as_deref()
        .map(|q| super::grant_org(&settings.grants, q).to_string());
    let org = org.as_deref();
    let chosen: Vec<Context> = match &args.who.patient {
        Some(q) => vec![crate::session::pick(&settings.grants, Some(q), org, &profile)?.clone()],
        None => settings
            .grants
            .iter()
            .filter(|c| org.is_none_or(|o| c.organization == o))
            .cloned()
            .collect(),
    };
    if let (Some(o), true) = (org, chosen.is_empty()) {
        return Err(CliError::NotFound(format!(
            "no patient of profile {profile} is signed in at `{o}`"
        ))
        .with_remedy(format!(
            "`{BIN} patients list --profile {profile}` shows who is, and where"
        )));
    }
    // By name, which needs no vault key. A sign-in another modmed stores while
    // this one waits for the lock is deleted with the rest, under it.
    let sessions = ctx.sessions(&signed_in);
    let deleted = std::cell::RefCell::new(Vec::new());
    ctx.lock.forget(|| {
        for c in &chosen {
            let account = c.account();
            let name = sessions.entry_name(&account)?;
            if sessions.delete(&account)? && !deleted.borrow().contains(&name) {
                deleted.borrow_mut().push(name);
            }
        }
        if ctx.current(&signed_in)?.is_none() {
            return Ok(());
        }
        ctx.update_settings(&signed_in, |s| {
            for c in &chosen {
                s.remove(&c.organization, &c.id);
            }
        })
    })?;
    let mut removed = deleted.into_inner();
    let mut done = json!({
        "profile": profile.as_str(),
        "removed": [],
        "signed_out": chosen.iter().map(Context::display).collect::<Vec<_>>(),
        "shared_kept_for": [],
        "vault_cleared": false,
    });
    if args.forget {
        let others = profiles_holding_sign_ins(ctx, &signed_in)?;
        if others.is_empty() {
            for environment in Environment::ALL {
                let entry = client_entry(environment);
                if ctx.vault.delete(&entry)? {
                    removed.push(entry);
                }
            }
            // With nothing left in the vault, its key item goes too, so modmed
            // leaves nothing in the Keychain.
            let left = ctx.vault.list()?;
            if left.names.is_empty() && left.unreadable.is_empty() {
                ctx.vault.clear()?;
                done["vault_cleared"] = true.into();
            }
        } else {
            done["shared_kept_for"] = others.into();
        }
    }
    done["removed"] = removed.into();
    Ok(done)
}

/// The other profiles that still hold a sign-in: a grant in the config, or
/// an entry in the vault (a leading `_` is no profile's).
fn profiles_holding_sign_ins(ctx: &Ctx, profile: &StoredProfile) -> Result<Vec<String>, CliError> {
    let profiles = ctx.configured()?;
    let mut others = std::collections::BTreeSet::new();
    for name in profiles.names() {
        let settings: crate::config::ProfileSettings = profiles.settings(name)?;
        if name != profile.name() && !settings.grants.is_empty() {
            others.insert(name.to_string());
        }
    }
    // An entry of no profile in this config is named by its storage name.
    for entry in ctx.vault.names().map_err(super::lost_key)? {
        if let Some((owner, _)) = entry.split_once('/') {
            if !owner.starts_with('_') && owner != profile.storage().as_str() {
                let named = profiles.names().find(|n| {
                    profiles
                        .stored(n)
                        .is_ok_and(|p| p.storage().as_str() == owner)
                });
                others.insert(named.map_or_else(|| owner.to_string(), |n| n.to_string()));
            }
        }
    }
    Ok(others.into_iter().collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cli::PatientArgs;
    use crate::config::Config;
    use pk_cli_auth::refresh_lock::RefreshLock;
    use pk_cli_auth::vault::{MemoryKeys, Vault};
    use pk_cli_config::profile::ProfileName;
    use pk_cli_config::ConfigStore;
    use std::sync::Arc;

    /// A context over a scratch directory and an in-memory key, with the
    /// profile `adult1` configured and selected.
    pub(crate) fn ctx(dir: &std::path::Path) -> Ctx {
        let store = ConfigStore::new("modmed").with_override(Some(dir.join("config.json")));
        let mut config = Config::default();
        config.profiles.add(ProfileName::parse("adult1").unwrap());
        store.save(&config).unwrap();
        Ctx {
            common: Default::default(),
            store: Arc::new(store),
            profile: Some("adult1".into()),
            vault: Arc::new(Vault::new(MemoryKeys::new(), dir.join("vault"))),
            lock: RefreshLock::at(dir.join("refresh.lock")),
            cache: dir.join("cache"),
            window: Box::new(|_, _| Err(CliError::Other("no browser in unit tests".into()))),
            browser_profiles: crate::commands::BrowserProfiles {
                forget: Box::new(|_| Ok(false)),
                kept: Box::new(|| Ok(Vec::new())),
            },
            any_port: true,
        }
    }

    #[test]
    fn set_credential_refuses_to_replace_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let pair = |id: &str, secret: &str| Some(ClientCredentials::new(id, secret).unwrap());
        store_pair(
            &ctx,
            Environment::Production,
            false,
            pair("client-one", "secret-one"),
        )
        .unwrap();
        let err = store_pair(
            &ctx,
            Environment::Production,
            false,
            pair("client-two", "secret-two"),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 6);
        store_pair(
            &ctx,
            Environment::Production,
            true,
            pair("client-two", "secret-two"),
        )
        .unwrap();
        let stored = credentials::read_client(&ctx.vault, Environment::Production)
            .unwrap()
            .unwrap();
        assert_eq!(stored.client_id, "client-two");
    }

    fn grant(id: &str, label: &str) -> Context {
        Context {
            id: id.into(),
            organization: crate::modmed::TEST_ORG_ID.into(),
            organization_name: None,
            label: Some(label.into()),
            relationship: None,
            fhir_user: None,
            signed_in_at: "2020-01-01T00:00:00Z".into(),
        }
    }

    fn forget() -> LogoutArgs {
        LogoutArgs {
            who: PatientArgs::default(),
            forget: true,
        }
    }

    fn keys(v: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        keys
    }

    fn source(stdin: bool, from_env: Option<&str>, test: bool) -> SetCredentialArgs {
        SetCredentialArgs {
            source: pk_cli_secrets::SecretSourceArgs {
                stdin,
                from_env: from_env.map(Into::into),
            },
            test,
            overwrite: false,
        }
    }

    #[test]
    fn test_picks_the_test_registration() {
        assert_eq!(environment_of(&source(true, None, true)), Environment::Test);
        assert_eq!(
            environment_of(&source(true, None, false)),
            Environment::Production
        );
    }

    #[test]
    fn stdin_and_from_env_together_are_refused_before_any_read() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        // The variable is never set: the refusal comes before it is read.
        let err = store_credential(&ctx, &source(true, Some("MODMED_TEST_NEVER_SET"), false))
            .unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(ctx.vault.names().unwrap().is_empty());
    }

    #[test]
    fn set_credential_names_its_environment_and_vault_entry() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let pair = ClientCredentials::new("client-one", "secret-one").unwrap();
        assert_eq!(
            store_pair(&ctx, Environment::Test, false, Some(pair)).unwrap(),
            json!({"environment": "test", "stored": true, "vault_entry": "_client/test"})
        );
    }

    #[test]
    fn logout_forget_keeps_what_profiles_share_while_another_holds_a_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        credentials::store_client(
            &ctx.vault,
            Environment::Test,
            &ClientCredentials::new("client-one", "secret-one").unwrap(),
        )
        .unwrap();
        let adult2 = ProfileName::parse("adult2").unwrap();
        let mut config = ctx.config().unwrap();
        config.profiles.add(adult2.clone());
        ctx.save_config(&config).unwrap();
        let mut settings = crate::config::ProfileSettings::default();
        settings.upsert(grant("pat-0002", "adult2"));
        ctx.save_settings(&adult2, &settings).unwrap();

        let done = signed_out(&ctx, &forget()).unwrap();
        assert_eq!(
            keys(&done),
            [
                "profile",
                "removed",
                "shared_kept_for",
                "signed_out",
                "vault_cleared"
            ]
        );
        assert_eq!(done["shared_kept_for"], json!(["adult2"]));
        assert_eq!(done["removed"], json!([]));
        assert_eq!(done["vault_cleared"], false);
        assert!(credentials::read_client(&ctx.vault, Environment::Test)
            .unwrap()
            .is_some());

        // adult2 signed out too: now the shared items go.
        let mut adult2_ctx = ctx;
        adult2_ctx.profile = Some("adult2".into());
        let done = signed_out(&adult2_ctx, &forget()).unwrap();
        assert_eq!(done["shared_kept_for"], json!([]));
        assert_eq!(done["removed"], json!(["_client/test"]));
        assert_eq!(done["vault_cleared"], true);
    }

    #[test]
    fn logout_by_org_matches_the_grants_id_or_name() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let mut settings = crate::config::ProfileSettings::default();
        settings.upsert(grant("pat-0001", "adult1"));
        let mut other = grant("pat-0002", "adult1");
        other.organization = "example.mmi".into();
        other.organization_name = Some("Example Dermatology".into());
        settings.upsert(other);
        let adult1 = ProfileName::parse("adult1").unwrap();
        ctx.save_settings(&adult1, &settings).unwrap();
        let at = |org: &str| LogoutArgs {
            who: PatientArgs {
                patient: None,
                org: Some(org.into()),
            },
            forget: false,
        };
        // A practice where nobody is signed in is not found, and signs nobody out.
        let err = signed_out(&ctx, &at("elsewhere.mmi")).unwrap_err();
        assert_eq!(err.exit_code(), 4, "{err}");
        assert!(err
            .remedy()
            .unwrap()
            .contains("patients list --profile adult1"));
        assert_eq!(
            ctx.settings(&ctx.config().unwrap(), &adult1)
                .unwrap()
                .grants
                .len(),
            2
        );
        let done = signed_out(&ctx, &at("example dermatology")).unwrap();
        assert_eq!(done["signed_out"], json!(["adult1"]));
        let left = ctx.settings(&ctx.config().unwrap(), &adult1).unwrap();
        assert_eq!(left.grants.len(), 1);
        assert_eq!(left.grants[0].organization, "test");
    }

    #[test]
    fn a_sign_in_that_ends_without_one_names_the_same_command() {
        let profile = ProfileName::parse("adult1").unwrap();
        let org = Org::test("http://127.0.0.1:9/fhir");
        let args = |label: Option<&str>, no_browser, timeout| LoginArgs {
            org: "test".into(),
            label: label.map(Into::into),
            no_browser,
            timeout,
        };
        assert_eq!(
            login_again(&profile, &org, &args(None, false, LOGIN_TIMEOUT)),
            "run `modmed auth login --profile adult1 --org test` again"
        );
        assert_eq!(
            login_again(&profile, &org, &args(Some("child1"), true, LOGIN_TIMEOUT)),
            "run `modmed auth login --profile adult1 --org test --label child1 --no-browser` again"
        );
        assert_eq!(
            login_again(&profile, &org, &args(None, false, 30)),
            "run `modmed auth login --profile adult1 --org test --timeout 30` again"
        );
        let kept = CliError::Auth("refused".into()).with_remedy("ask the practice");
        assert_eq!(or_again(kept, "again").remedy(), Some("ask the practice"));
        assert_eq!(
            or_again(CliError::Auth("timed out".into()), "again").remedy(),
            Some("again")
        );
    }

    #[test]
    fn config_is_written_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let mut settings = crate::config::ProfileSettings::default();
        settings.upsert(grant("pat-0001", "adult1"));
        ctx.save_settings(&ProfileName::parse("adult1").unwrap(), &settings)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(ctx.store.path().unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn logout_forget_removes_both_clients_and_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        for environment in Environment::ALL {
            credentials::store_client(
                &ctx.vault,
                environment,
                &ClientCredentials::new("client-one", "secret-one").unwrap(),
            )
            .unwrap();
        }
        logout(&ctx, &forget()).unwrap();
        assert!(ctx.vault.names().unwrap().is_empty());
        // The profile stays configured: `profiles remove` removes it.
        assert!(ctx
            .config()
            .unwrap()
            .profiles
            .contains(&ProfileName::parse("adult1").unwrap()));
    }

    #[test]
    fn a_login_command_without_a_profile_is_a_usage_error_before_anything_else() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(dir.path());
        ctx.profile = None;
        let err = status_of(&ctx).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("profiles: adult1"), "{err}");
        ctx.profile = Some("adult2".into());
        let err = status_of(&ctx).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("adult2"), "{err}");
    }

    #[test]
    fn the_test_organization_needs_a_test_server_configured() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let config = ctx.config().unwrap();
        let err = ctx.resolve_org(&config, "test").unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.remedy().unwrap().contains("test_fhir_base"));
        let mut config = config;
        config.test_fhir_base = Some("http://127.0.0.1:9/fhir".into());
        assert_eq!(ctx.resolve_org(&config, "TEST").unwrap().id, "test");
    }

    #[test]
    fn labels_are_short_and_plain() {
        for ok in ["adult1", "child-2", "a.b_c"] {
            check_label(ok).unwrap();
        }
        let long = "x".repeat(41);
        for bad in ["", "has space", "ünïcode", long.as_str()] {
            assert_eq!(check_label(bad).unwrap_err().exit_code(), 2, "{bad}");
        }
    }
}

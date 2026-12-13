//! `modmed profiles`: the logins modmed keeps, one per patient portal account.
//! The commands are cli-common's. A profile's patients are in its config
//! settings; its sign-ins in the vault and its browser profile go by its storage
//! name.

use std::cell::Cell;

use pk_cli_auth::profile::{remove_vault_leftover, remove_with_browser, vault_leftovers};
use pk_cli_auth::vault::KeyState;
use pk_cli_config::profile::command::{
    run_without_adopt, update_in, Change, DropEntry, ProfileHost,
};
use pk_cli_config::profile::leftovers::{Leftover, Leftovers, LeftoversArgs};
use pk_cli_config::profile::{Profiles, StoredProfile};
use pk_cli_core::CliError;
use pk_med_smart::SessionStore;

use super::{lost_key, sweep, Ctx, BIN};
use crate::cli::ProfilesCmd;
use crate::config::Config;

pub fn run(ctx: &Ctx, cmd: &ProfilesCmd) -> Result<(), CliError> {
    match cmd {
        ProfilesCmd::Shared(cmd) => run_without_adopt(cmd, &Host(ctx), &ctx.common),
    }
}

/// What cli-common's `profiles` commands ask of modmed.
pub struct Host<'a>(pub &'a Ctx);

impl ProfileHost for Host<'_> {
    type Help = crate::cli::Help;
    fn bin(&self) -> &str {
        BIN
    }
    fn load(&self) -> Result<Profiles, CliError> {
        self.0.configured()
    }
    fn save(&self, profiles: &Profiles) -> Result<(), CliError> {
        self.update(&mut |now| {
            *now = profiles.clone();
            Ok(())
        })
    }
    fn update(&self, change: Change<'_>) -> Result<(), CliError> {
        update_in(&self.0.store, |c: &mut Config| &mut c.profiles, change)
    }

    /// Whatever can refuse does so first, with everything in place: the
    /// keychain, and a Chrome open on the browser profile. The sign-ins its settings list go by their names, which needs no
    /// key, and any other of the profile when the key is at hand without a
    /// dialog. Settings that do not read name no sign-in: then the key is needed.
    /// The client credentials are every profile's and stay.
    fn remove_data(&self, gone: &StoredProfile, drop_entry: DropEntry<'_>) -> Result<(), CliError> {
        let ctx = self.0;
        let check = || match ctx.current(gone) {
            Ok(_) => ctx.vault.reachable(),
            Err(_) => read_key(ctx),
        };
        let swept = Cell::new(true);
        let delete = || match ctx.current(gone) {
            // Another removal took the profile, and its sign-ins with it.
            Ok(None) => Ok(()),
            Ok(Some((_, s))) => {
                let sessions = ctx.sessions(gone);
                for c in &s.grants {
                    sessions.delete(&c.account())?;
                }
                swept.set(sweep(&ctx.vault, gone)?);
                Ok(())
            }
            Err(_) => ctx.vault.remove_owned(gone).map(drop).map_err(lost_key),
        };
        remove_with_browser(
            &ctx.lock,
            gone,
            check,
            &ctx.browser_profiles.forget,
            delete,
            drop_entry,
        )?;
        if !swept.get() {
            ctx.note(format!(
                "Only the sign-ins the profile lists were looked for: `{BIN} profiles leftovers` \
                 lists any other kept under `{}`",
                gone.storage()
            ));
        }
        Ok(())
    }

    fn leftovers(&self, args: &LeftoversArgs, found: &mut Leftovers) -> Result<(), CliError> {
        vault_leftovers(&self.0.vault, args, &[], found).map_err(lost_key)?;
        for storage in (self.0.browser_profiles.kept)()? {
            found.browser_profile(storage);
        }
        Ok(())
    }

    /// The steps that can refuse come first, with everything then left in
    /// place: the keychain, then the browser profile (a Chrome open on it).
    fn remove_leftover(&self, left: &Leftover) -> Result<(), CliError> {
        let ctx = self.0;
        if left.entries > 0 {
            read_key(ctx)?;
        }
        (ctx.browser_profiles.forget)(&left.storage_name)?;
        let removed = ctx.lock.forget(|| remove_vault_leftover(&ctx.vault, left));
        removed.map(drop).map_err(lost_key)
    }
}

/// The vault's key, which what is asked next needs: lost or not given, nothing
/// changes.
fn read_key(ctx: &Ctx) -> Result<(), CliError> {
    match ctx.vault.read_key()? {
        KeyState::Lost(e) => Err(lost_key(e)),
        KeyState::NoEntries | KeyState::Read => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::auth::tests::ctx;
    use crate::config::ProfileSettings;
    use crate::session::Context;
    use pk_cli_config::profile::command::ProfilesWithoutAdopt;
    use pk_cli_config::profile::ProfileName;
    use serde_json::json;

    /// A stored sign-in as pk-med-smart encodes it.
    fn stored_session(id: &str) -> String {
        json!({
            "format": 1,
            "organization": "test",
            "patient": id,
            "fhir_base": "http://127.0.0.1:9/fhir",
            "issuer": null,
            "token_endpoint": "http://127.0.0.1:9/token",
            "client_id": "client-one",
            "scope": "patient/*.read",
            "tokens": { "access_token": "a", "token_type": "Bearer", "obtained_at": 1 },
        })
        .to_string()
    }

    fn shared(ctx: &Ctx, cmd: ProfilesWithoutAdopt) -> Result<(), CliError> {
        run(ctx, &ProfilesCmd::Shared(cmd))
    }

    fn remove(ctx: &Ctx, name: &str, force: bool) -> Result<(), CliError> {
        let name = name.into();
        shared(ctx, ProfilesWithoutAdopt::Remove { name, force })
    }

    fn add(ctx: &Ctx, name: &str) -> Result<(), CliError> {
        shared(ctx, ProfilesWithoutAdopt::Add { name: name.into() })
    }

    #[test]
    fn remove_takes_the_sign_ins_and_the_config_and_leaves_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        add(&ctx, "adult2").unwrap();
        let adult1 = ProfileName::parse("adult1").unwrap();
        let adult2 = ProfileName::parse("adult2").unwrap();
        let session = pk_med_smart::decode_session(&stored_session("pat-0001")).unwrap();
        let c = Context::from_session(&session, None, None, "2026-01-01T00:00:00Z".into());
        for p in [&adult1, &adult2] {
            ctx.sessions(&ctx.stored(p).unwrap())
                .save(&session)
                .unwrap();
            let mut s = ProfileSettings::default();
            s.upsert(c.clone());
            ctx.save_settings(p, &s).unwrap();
        }
        let one = ctx.stored(&adult1).unwrap();
        remove(&ctx, "adult1", true).unwrap();
        let config = ctx.config().unwrap();
        assert!(!config.profiles.contains(&adult1));
        assert!(config.profiles.contains(&adult2));
        assert!(ctx.sessions(&one).accounts().unwrap().is_empty());
        let two = ctx.stored(&adult2).unwrap();
        assert_eq!(ctx.sessions(&two).accounts().unwrap().len(), 1);
        assert_eq!(remove(&ctx, "adult1", true).unwrap_err().exit_code(), 2);
    }

    #[test]
    fn remove_without_force_off_a_terminal_asks_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(dir.path());
        // `--json` never asks, whatever stdin is.
        ctx.common.json = true;
        assert_eq!(remove(&ctx, "adult1", false).unwrap_err().exit_code(), 6);
        assert!(ctx
            .config()
            .unwrap()
            .profiles
            .contains(&ProfileName::parse("adult1").unwrap()));
    }

    #[test]
    fn adding_a_profile_that_is_there_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        add(&ctx, "adult2").unwrap();
        assert_eq!(add(&ctx, "adult2").unwrap_err().exit_code(), 2);
    }

    #[test]
    fn a_remove_whose_browser_profile_stays_keeps_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(dir.path());
        ctx.browser_profiles.forget =
            Box::new(|_| Err(CliError::Other("Chrome holds the profile".into())));
        assert!(remove(&ctx, "adult1", true).is_err());
        assert!(ctx
            .config()
            .unwrap()
            .profiles
            .contains(&ProfileName::parse("adult1").unwrap()));
    }

    #[test]
    fn a_profile_name_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        for bad in ["", "Adult1", "_client", "has space", "a/b"] {
            assert_eq!(add(&ctx, bad).unwrap_err().exit_code(), 2, "{bad}");
        }
    }
}

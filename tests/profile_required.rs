//! Every command names its login, and nothing picks one silently
//! (medical-common DESIGN.md §1.1). The tests are pk-med-records'; this is
//! modmed's command table.

use clap::CommandFactory;
use pk_med_records::test_util::commands::{Commands, Needs::*};

fn commands() -> Commands {
    Commands::new(
        env!("CARGO_BIN_EXE_modmed"),
        modmed::cli::Cli::command(),
        // The arguments leave only the command's login missing.
        &[
            (
                "auth set-credential",
                &["--from-env", "MODMED_TEST_UNSET_VAR"],
                Nothing,
            ),
            ("auth login", &["--org", "test"], Login),
            ("auth status", &[], Login),
            ("auth logout", &[], Login),
            ("auth key", &[], Nothing),
            ("auth reset", &[], Nothing),
            ("patients list", &[], Login),
            ("records export", &["--ndjson"], Records),
            ("documents list", &[], Records),
            ("documents download", &["doc-1", "-o", "out"], Records),
            ("api", &["GET", "Patient/x"], Login),
            // These download ModMed's directories. An argument stops each before
            // that, since a request would wait on the trap.
            (
                "orgs refresh",
                &["--config", "/dev/null/config.json"],
                Nothing,
            ),
            ("orgs list", &["--state", "XYZ"], Nothing),
            (
                "orgs search",
                &["example", "--config", "/dev/null/config.json"],
                Nothing,
            ),
            ("profiles list", &[], Nothing),
            ("profiles add", &["adult9"], Nothing),
            ("profiles rename", &["adult1", "adult9"], Nothing),
            ("profiles remove", &["adult1"], Nothing),
            ("profiles leftovers", &[], Nothing),
            ("config path", &[], Nothing),
            ("config show", &[], Nothing),
            ("config set", &["redirect_port", "8123"], Nothing),
            ("config unset", &["redirect_port"], Nothing),
            ("registration", &[], Nothing),
            ("self-update", &["--check"], Nothing),
            ("completions", &["bash"], Nothing),
            ("info", &[], Nothing),
        ],
    )
    // `profiles leftovers` lists the vault's entries: in the tests' sandbox, whose
    // vault is a plain file, it is the command that shows that trap springs.
    .reads_a_sign_in(&["profiles", "leftovers"])
}

pk_med_records::command_tests!(commands());

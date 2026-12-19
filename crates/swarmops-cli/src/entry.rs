//! The program's entry ([`run`]): the command line read and answered, a panic turned into an
//! `E_INTERNAL` envelope, and the envelope written to stdout with the exit code. After an
//! operation that moved a ref, once the envelope is out, `serve.git` is prepared, detached
//! (`commands::prepare`, the M17 design §4.3). After an operation that committed, once the
//! envelope is out, the view work its commits left is stepped ([`finish`]). After a command that
//! went well, last of all, automatic update: the note an earlier one left, and once a day the
//! look for a newer release, detached (`commands::update`).
//!
//! ```text
//! run ─▶ guarded(respond) ─▶ gitlike::parse ─▶ answer ─▶ guarded(commands::run) ─▶ emit ─▶ spawn
//!                                                                                      ├──▶ step
//!                                                                                      └──▶ update
//! ```

use std::ffi::OsString;
use std::io::{self, IsTerminal as _, Write as _};
use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::Instant;

use clap::error::ErrorKind;
use swarmops_api::ErrorCode;
use swarmops_ws::RealFs;
use swarmops_ws::workspace::{self, Locate};

use crate::cli::{Global, Parsed};
use crate::commands::prepare::{self, After};
use crate::commands::{Ctx, Used, update};
use crate::gitlike::{self, Place};
use crate::output::{Format, Printed, Stdout};
use crate::{cli, commands, context, help};

/// What follows an envelope once it is out: neither changes the envelope or the exit code.
#[derive(Default)]
struct Followup {
    /// The preparation of `serve.git`, after a ref move.
    prepare: Option<After>,
    /// The store whose view work an operation that committed left, as the user named it.
    step: Option<String>,
    /// Whether automatic update follows: a command that went well, of an operation it follows
    /// ([`updates_after`]).
    update: bool,
}

/// Runs the command line the process was started with, and gives the code to exit with: the
/// whole program, which `swarmops` and `so` both run.
pub fn run() -> ExitCode {
    let started = Instant::now();
    let stdout = if io::stdout().is_terminal() {
        Stdout::Terminal
    } else {
        Stdout::Other
    };
    // 1. This guard catches a panic before the operation is known, while the line is read; the
    //    one in `respond` a panic while the operation runs, and names it.
    let mut then = Followup::default();
    let printed = guarded(
        cli::NO_OP,
        Format::Json {
            layout: stdout.layout(),
        },
        started,
        None,
        || {
            let (printed, next) = respond(started, stdout);
            then = next;
            printed
        },
    );

    // 2. The envelope out, then what follows it.
    let terminal = io::stderr().is_terminal();
    let update = |log: &mut dyn io::Write| {
        update::after_command(&|name| std::env::var_os(name), terminal, log);
    };
    finish(
        &printed,
        then,
        emit,
        Used::step_views,
        update,
        &mut io::stderr(),
    )
}

/// Writes `printed` with `write`, then runs what follows it, in this order: the preparation
/// after a ref move, never waited for; the step of the view work an operation that committed
/// left; and `update`, automatic update, after a command it follows. A step's error goes to
/// `log` and nowhere else, and `update` writes there what it has to say: what becomes of any of
/// the three changes neither the envelope nor the exit code.
fn finish(
    printed: &Printed,
    then: Followup,
    write: impl FnOnce(&Printed) -> ExitCode,
    step: impl FnOnce(&str) -> Result<(), String>,
    update: impl FnOnce(&mut dyn io::Write),
    log: &mut impl io::Write,
) -> ExitCode {
    let code = write(printed);
    if let Some(after) = then.prepare {
        let _ = prepare::spawn(&after);
    }
    if let Some(store) = then.step
        && let Err(why) = step(&store)
    {
        let _ = writeln!(log, "swarmops: view work not stepped: {why}");
    }
    if then.update {
        update(log);
    }
    code
}

/// Whether automatic update follows the run of operation `op` that printed `printed`: one that
/// went well, of an operation it follows (`cli::update_follows`). So it follows no refused
/// line, no failure and no panic, and nothing a program runs for a protocol.
fn updates_after(op: &str, printed: &Printed) -> bool {
    printed.exit == 0 && cli::update_follows(op)
}

/// What the command line asks for, done: the envelope to print, or nothing more for help or
/// the version, which clap has printed, and the preparation to start once it is out. For a line
/// that runs `mcp`, `serve` or `auth git-credential`, the envelope has gone to stderr
/// ([`on_stderr`]).
fn respond(started: Instant, stdout: Stdout) -> (Printed, Followup) {
    let args: Vec<OsString> = std::env::args_os().collect();
    let parsed = gitlike::parse(&args, &place);
    if parsed.runs_mcp() {
        let (printed, after) = answer(parsed, &args, started, stdout);
        (on_stderr(printed), after)
    } else {
        answer(parsed, &args, started, stdout)
    }
}

/// Where the line was typed, for git's verbs (`gitlike`): asked only for a line clap refused.
fn place() -> Place {
    let Some(here) = context::here() else {
        return Place::Elsewhere;
    };
    match workspace::find(&Locate::Cwd(here.clone()), None, &RealFs::new()) {
        Ok(found) if found.dir == here => Place::Root,
        Ok(_) => Place::Below,
        Err(e) if e.code == ErrorCode::WsNotFound.as_str() => Place::Elsewhere,
        // A `workspace.json` that cannot be read: the `ws` command reports it.
        Err(_) => Place::Root,
    }
}

/// What `parsed`, read from `args`, asks for, done: [`respond`] before it says where the
/// envelope goes.
fn answer(
    parsed: Parsed,
    args: &[OsString],
    started: Instant,
    stdout: Stdout,
) -> (Printed, Followup) {
    let env = |name: &str| std::env::var_os(name);
    match parsed {
        Parsed::Text(text) => {
            // Text for a person, not an envelope, so a write that fails is not reported.
            let _ = text.print();
            let printed = Printed {
                stdout: String::new(),
                exit: 0,
            };
            (printed, Followup::default())
        }
        Parsed::Usage {
            error,
            bin,
            path,
            global,
        } => {
            let format = context::format(&global, &env, stdout)
                .unwrap_or_else(|_| context::json_format(&global, stdout));
            // git's line first, if the refused line is a git verb's.
            let first = gitlike::hint(&error, &path, bin.as_deref(), args, &place);
            let mut printed =
                commands::usage(&error, bin.as_deref(), &path, first, format, started);

            // A person at a terminal who named no command reads the help screen instead: text
            // like `--help`'s, so a write that fails is not reported. The exit code stays the
            // usage error's.
            if reads_help(&error, &global, &env, stdout) {
                let _ = cli::help_screen(bin.as_deref(), &path).print_help();
                printed.stdout = String::new();
            }
            (printed, Followup::default())
        }
        Parsed::Run(cli, op) => match context::format(&cli.global, &env, stdout) {
            Ok(format) => {
                // Made outside the guard, so that a panic's envelope can read what it used.
                let ctx = Ctx {
                    global: &cli.global,
                    env: &env,
                    format,
                    started,
                    used: Used::default(),
                };
                let printed = guarded(op, format, started, Some(&ctx.used), || {
                    commands::run(&ctx, op, cli.command)
                });
                let then = Followup {
                    prepare: ctx.used.take_after(),
                    step: ctx.used.take_step(),
                    update: updates_after(op, &printed),
                };
                (printed, then)
            }
            Err(error) => {
                let format = context::json_format(&cli.global, stdout);
                (
                    commands::failed(op, error, format, started),
                    Followup::default(),
                )
            }
        },
    }
}

/// Whether the line clap refused with `error` is answered with a help screen and not with the
/// usage error's envelope: a line that names no command, the program alone or a command
/// family alone (clap's missing subcommand), at a terminal where no format is forced, neither
/// by `--json` nor by `SWARMOPS_FORMAT=json` (`help::bare`). Every other refused line, and
/// every line whose stdout is no terminal, prints what it printed before.
fn reads_help(
    error: &clap::Error,
    global: &Global,
    env: &dyn Fn(&str) -> Option<OsString>,
    stdout: Stdout,
) -> bool {
    // Of `--json` and `--human` the line keeps the one given last (`cli::parse` settles them).
    error.kind() == ErrorKind::MissingSubcommand
        && help::bare(stdout, global.json, env(context::FORMAT_ENV).as_deref())
}

/// `printed`, with what it holds for stdout written to stderr instead: what `swarmops mcp` prints
/// before it serves, since its stdout belongs to the protocol, and likewise what `serve` and
/// `auth git-credential` return. The exit code stays the same.
fn on_stderr(printed: Printed) -> Printed {
    let Printed { stdout, exit } = printed;
    if !stdout.is_empty() {
        // The exit code says the command failed even if this write does not reach anyone.
        let _ = io::stderr().write_all(stdout.as_bytes());
    }
    Printed {
        stdout: String::new(),
        exit,
    }
}

/// Runs `run`, which prints operation `op`'s envelope, and turns a panic in it into an
/// `E_INTERNAL` envelope (exit 1) with the panic's message, and the `meta.repo` and
/// `meta.resolved` of what the command had `used` (none before there is a command).
fn guarded(
    op: &str,
    format: Format,
    started: Instant,
    used: Option<&Used>,
    run: impl FnOnce() -> Printed,
) -> Printed {
    panic::catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|payload| {
        let error = commands::panicked(&*payload);
        match used {
            Some(used) => commands::failed_after(op, error, used, format, started),
            None => commands::failed(op, error, format, started),
        }
    })
}

/// Writes `printed` to stdout and exits with its code; if stdout fails, says so on stderr
/// and exits non-zero, since the caller did not get the envelope. Nothing to print (help or
/// the version, which clap printed) leaves stdout alone, so that a reader that went away
/// early is not reported.
fn emit(printed: &Printed) -> ExitCode {
    if printed.stdout.is_empty() {
        return ExitCode::from(printed.exit);
    }
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(printed.stdout.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::from(printed.exit),
        Err(e) => {
            let _ = writeln!(io::stderr(), "swarmops: cannot write the envelope: {e}");
            ExitCode::from(printed.exit.max(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use serde_json::{Value, json};
    use swarmops_api::{
        ChangeInput, ChangeOp, CommitReq, ContentInput, Identity, OpError, ShowReq, StoreOps,
    };
    use swarmops_ops::LocalOps;

    use super::*;
    use crate::output::Layout;

    fn envelope(printed: &Printed) -> Value {
        serde_json::from_str(&printed.stdout).expect("one JSON document")
    }

    // Cargo's alone: under Rattle a panic ends the process, and `guarded` catches none.
    #[cfg(panic = "unwind")]
    #[test]
    fn a_panic_is_e_internal_with_its_message() {
        let format = Format::Json {
            layout: Layout::Compact,
        };
        let printed = guarded("commit", format, Instant::now(), None, || panic!("boom"));
        assert_eq!(printed.exit, 1);
        let json = envelope(&printed);
        assert_eq!(
            (json["ok"].as_bool(), json["op"].as_str()),
            (Some(false), Some("commit"))
        );
        assert_eq!(json["error"]["code"], "E_INTERNAL");
        assert_eq!(json["error"]["exit"], 1);
        let message = json["error"]["message"].as_str().unwrap();
        assert!(message.ends_with(": boom"), "{message}");
        // Before a command has named a store, there is none to report.
        assert_eq!(json["meta"].get("repo"), None);
        assert_eq!(json["meta"]["resolved"], json!({}));

        // A formatted message is a String payload, and stays on one line.
        let printed = guarded("show", format, Instant::now(), None, || {
            panic!("{}", "two\nlines")
        });
        let message = envelope(&printed)["error"]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(message.ends_with(r": two\nlines"), "{message}");
    }

    /// A panic after the command named its store and resolved a revision reports both, as the
    /// command's own envelope would. Cargo's alone, as the test above is.
    #[cfg(panic = "unwind")]
    #[test]
    fn a_panic_keeps_the_store_named_and_what_it_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let store = format!("{}/store", dir.path().to_str().unwrap());
        let (ops, _) = LocalOps::init(Path::new(&store), "acme").unwrap();
        let who = Identity::parse("agent/worker-1").unwrap();
        let mut change = ChangeInput::new("a.txt", ChangeOp::Put);
        change.content = Some(ContentInput::Inline("a".to_owned()));
        let req = CommitReq::new(vec![change], "m");
        let id = ops.commit(&who, req).unwrap().changeset;
        drop(ops);

        let global = Global {
            repo: Some(store.clone()),
            ..Global::default()
        };
        let env = |_: &str| -> Option<OsString> { None };
        let format = Format::Json {
            layout: Layout::Compact,
        };
        let ctx = Ctx {
            global: &global,
            env: &env,
            format,
            started: Instant::now(),
            used: Used::default(),
        };
        let printed = guarded("show", format, ctx.started, Some(&ctx.used), || {
            ctx.on_store(
                "show",
                || Ok(()),
                |ops, ()| -> Result<(), OpError> {
                    let mut req = ShowReq::new(id.as_str());
                    req.max_changes = 1;
                    ops.show(req)?;
                    panic!("boom after a read")
                },
            )
        });
        let json = envelope(&printed);
        assert_eq!(json["error"]["code"], "E_INTERNAL");
        assert_eq!(json["meta"]["repo"], store.as_str());
        assert_eq!(json["meta"]["resolved"], json!({ id.as_str(): id }));
    }

    /// The line `words`, as `so` reads it: a usage error, and whether it is answered with a
    /// help screen when stdout is `stdout` and `SWARMOPS_FORMAT` holds `format`.
    fn help_for(words: &[&str], stdout: Stdout, format: Option<&str>) -> bool {
        let line: Vec<OsString> = std::iter::once("so")
            .chain(words.iter().copied())
            .map(OsString::from)
            .collect();
        let Parsed::Usage { error, global, .. } = cli::parse(&line) else {
            panic!("{words:?}: a usage error");
        };
        let env = |name: &str| -> Option<OsString> {
            assert_eq!(name, context::FORMAT_ENV, "the one variable the rule reads");
            format.map(OsString::from)
        };
        reads_help(&error, &global, &env, stdout)
    }

    /// The bare-command rule, in both directions: at a terminal a line that names no command
    /// reads its help, unless `--json` (the last of `--json` and `--human`) or
    /// `SWARMOPS_FORMAT=json` forces a format; a pipe never reads it; and a line refused for
    /// anything else reads it nowhere.
    #[test]
    fn a_bare_line_reads_help_only_at_a_terminal_that_asked_for_no_envelope() {
        let bare: [&[&str]; 9] = [
            &[],
            &["ws"],
            &["ref"],
            &["op"],
            &["blob"],
            &["git"],
            &["auth"],
            &["--repo", "s"],
            &["--repo", "s", "ws"],
        ];
        for words in bare {
            // 1. A person at a terminal.
            assert!(help_for(words, Stdout::Terminal, None), "{words:?}");
            assert!(
                help_for(words, Stdout::Terminal, Some("human")),
                "{words:?}"
            );

            // 2. A terminal, but the envelope was asked for.
            assert!(
                !help_for(words, Stdout::Terminal, Some("json")),
                "{words:?}"
            );
            let json: Vec<&str> = words.iter().copied().chain(["--json"]).collect();
            assert!(!help_for(&json, Stdout::Terminal, None), "{json:?}");
            assert!(
                !help_for(&json, Stdout::Terminal, Some("human")),
                "{json:?}"
            );

            // 3. Not a terminal: the envelope, whatever else is set.
            for format in [None, Some("human"), Some("json")] {
                assert!(
                    !help_for(words, Stdout::Other, format),
                    "{words:?} {format:?}"
                );
            }
        }

        // Of --json and --human, the later wins, as for every command.
        assert!(help_for(&["--json", "--human"], Stdout::Terminal, None));
        assert!(!help_for(&["--human", "--json"], Stdout::Terminal, None));
        assert!(help_for(
            &["--json", "ws", "--human"],
            Stdout::Terminal,
            None
        ));
        // The variable's json forces the format whatever the flag: with `--human` the line
        // prints its error as text, as it did before.
        assert!(!help_for(&["--human"], Stdout::Terminal, Some("json")));
        assert!(!help_for(
            &["ws", "--human"],
            Stdout::Terminal,
            Some("json")
        ));
        assert!(help_for(&["--human"], Stdout::Terminal, Some("human")));
        assert!(!help_for(&["--json"], Stdout::Terminal, Some("human")));

        // A line refused for anything else keeps its envelope, at a terminal too.
        for words in [
            &["frobnicate"][..],
            &["ws", "frobnicate"],
            &["ws", "--frob"],
            &["log", "-n", "many"],
            &["blob", "has"],
        ] {
            assert!(!help_for(words, Stdout::Terminal, None), "{words:?}");
        }
    }

    #[test]
    fn no_panic_passes_the_envelope_through() {
        let format = Format::Human;
        let printed = Printed {
            stdout: "name: acme\n".to_owned(),
            exit: 0,
        };
        let passed = guarded("repo_info", format, Instant::now(), None, || {
            printed.clone()
        });
        assert_eq!(passed, printed);
    }

    /// The envelope is written before the step runs, and a step's error goes to the log: the
    /// exit code is the envelope's. Automatic update comes last, and only where it follows.
    #[test]
    fn the_reply_is_written_before_the_step_and_the_update() {
        let order = std::cell::RefCell::new(Vec::new());
        let printed = Printed {
            stdout: "{}".to_owned(),
            exit: 0,
        };
        let then = |store: &str, update: bool| Followup {
            prepare: None,
            step: Some(store.to_owned()),
            update,
        };
        let no_update = |_: &mut dyn io::Write| panic!("no automatic update follows");

        // 1. A step that works: after the write, on the store the operation named; then the
        //    update, which writes what it says to the log.
        let mut log = Vec::new();
        let code = finish(
            &printed,
            then("store", true),
            |_| {
                order.borrow_mut().push("write".to_owned());
                ExitCode::SUCCESS
            },
            |store| {
                order.borrow_mut().push(format!("step {store}"));
                Ok(())
            },
            |log| {
                order.borrow_mut().push("update".to_owned());
                let _ = writeln!(log, "swarmops: a note");
            },
            &mut log,
        );
        assert_eq!(*order.borrow(), ["write", "step store", "update"]);
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(log, b"swarmops: a note\n");

        // 2. A step that fails: logged, the exit code stays the envelope's, and the update
        //    still follows.
        let mut log = Vec::new();
        let mut updated = false;
        let code = finish(
            &printed,
            then("store", true),
            |_| ExitCode::SUCCESS,
            |_| Err("the lock is held".to_owned()),
            |_| updated = true,
            &mut log,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        let logged = String::from_utf8(log).unwrap();
        assert!(logged.contains("the lock is held"), "{logged}");
        assert!(updated);

        // 3. No step noted, none run; the update follows a command that read only, too.
        let mut log = Vec::new();
        let mut updated = false;
        let reads = Followup {
            update: true,
            ..Followup::default()
        };
        let code = finish(
            &printed,
            reads,
            |_| ExitCode::SUCCESS,
            |_| panic!("a read-only operation steps nothing"),
            |_| updated = true,
            &mut log,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(log, Vec::<u8>::new());
        assert!(updated);

        // 4. No update noted, none run: the step alone, and nothing at all by default. The exit
        //    code is the envelope's whatever follows.
        let failed = Printed {
            stdout: "{}".to_owned(),
            exit: 4,
        };
        let mut stepped = false;
        let code = finish(
            &failed,
            then("store", false),
            |printed| ExitCode::from(printed.exit),
            |_| {
                stepped = true;
                Ok(())
            },
            no_update,
            &mut log,
        );
        assert_eq!(code, ExitCode::from(4));
        assert!(stepped);
        let code = finish(
            &printed,
            Followup::default(),
            |_| ExitCode::SUCCESS,
            |_| panic!("nothing is stepped"),
            no_update,
            &mut log,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(log, Vec::<u8>::new());
    }

    /// Automatic update follows a command that went well, and no other run: not a failure
    /// (a refused line and a panic are failures), and not what a program runs for a protocol,
    /// the detached preparation, a harness's hook or `update` itself.
    #[test]
    fn automatic_update_follows_only_a_command_that_went_well() {
        let ended = |exit: u8| Printed {
            stdout: "{}".to_owned(),
            exit,
        };
        for op in ["whoami", "commit", "repo_info", "derive", "auth_status"] {
            assert!(updates_after(op, &ended(0)), "{op}");
            for exit in [1, 2, 3, 4, 5, 6] {
                assert!(!updates_after(op, &ended(exit)), "{op} exit {exit}");
            }
        }
        for op in [
            "mcp",
            "serve",
            "auth_git_credential",
            cli::SERVE_PREPARE,
            "ws_hook",
            "update",
        ] {
            assert!(!updates_after(op, &ended(0)), "{op}");
        }

        // Help and the version, which clap prints, and a refused line note no update at all.
        assert!(!Followup::default().update);
    }
}

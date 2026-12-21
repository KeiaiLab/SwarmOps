//! Compares clap's derives with the impls `swarmops-expand` writes in their place: the commands
//! they build, every help screen, the version, the values of the enums, and what thousands of
//! command lines parse to, as a fresh value and as an update of one.

use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

use clap::{Arg, Args, Command, CommandFactory, Parser, Subcommand, ValueEnum};
use swarmops_expand_diff_clap::{mine, real};

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    /// The next number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number below `bound`.
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    /// One of `items`.
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// Values that some argument takes and others refuse.
const POOL: [&str; 24] = [
    "1",
    "2",
    "0",
    "17",
    "100001",
    "-3",
    "main",
    "release/1",
    "a/b.txt",
    "",
    "x y",
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "3:9",
    "9:3",
    "a/b.txt=100755",
    "a=b",
    "release/1=abc:main~1",
    "tags/v1=new:delete",
    "true",
    "false",
    "claude/one",
    "https://example.com/r.git",
    "origin",
    "été",
];

/// Text with the names of the two modules taken out of it.
fn neutral(text: &str) -> String {
    text.replace("::real::", "::").replace("::mine::", "::")
}

/// Every command of the tree under `command`, each with the names that lead to it.
fn walk<'a>(
    command: &'a Command,
    path: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, &'a Command)>,
) {
    out.push((path.clone(), command));
    for sub in command.get_subcommands() {
        path.push(sub.get_name().to_owned());
        walk(sub, path, out);
        path.pop();
    }
}

/// Everything a built command says of itself and of each command under it.
fn screens(mut command: Command) -> Vec<(String, String)> {
    command.build();
    let mut all = Vec::new();
    walk(&command, &mut Vec::new(), &mut all);
    let mut out = vec![("debug".to_owned(), neutral(&format!("{command:#?}")))];
    for (path, at) in all {
        let name = path.join(" ");
        let mut at = at.clone();
        out.push((format!("help of {name}"), at.render_help().to_string()));
        out.push((
            format!("long help of {name}"),
            at.render_long_help().to_string(),
        ));
        out.push((format!("usage of {name}"), at.render_usage().to_string()));
        out.push((format!("version of {name}"), at.render_version()));
        out.push((format!("long version of {name}"), at.render_long_version()));
    }
    out
}

/// What one argument may be given as, in words of a command line.
fn words(rng: &mut Rng, arg: &Arg) -> Vec<String> {
    let possible = arg.get_possible_values();
    let value = |rng: &mut Rng| {
        if !possible.is_empty() && rng.chance(85) {
            rng.pick(&possible).get_name().to_owned()
        } else if rng.chance(60) {
            "1".to_owned()
        } else {
            (*rng.pick(&POOL)).to_owned()
        }
    };
    let takes = arg.get_action().takes_values();
    let range = arg.get_num_args().unwrap_or_else(|| 1.into());
    if arg.is_positional() {
        let most = range.max_values().min(3);
        let count = if most > 1 { 1 + rng.below(most) } else { 1 };
        return (0..count).map(|_| value(rng)).collect();
    }
    let name = match (arg.get_long(), arg.get_short()) {
        (Some(long), Some(short)) if rng.chance(50) => {
            let _ = long;
            format!("-{short}")
        }
        (Some(long), _) => format!("--{long}"),
        (None, Some(short)) => format!("-{short}"),
        (None, None) => return Vec::new(),
    };
    if !takes || (range.min_values() == 0 && rng.chance(40)) {
        return vec![name];
    }
    let times = if rng.chance(12) { 2 } else { 1 };
    let mut out = Vec::new();
    for _ in 0..times {
        let value = value(rng);
        if arg.is_require_equals_set() || (name.starts_with("--") && rng.chance(40)) {
            out.push(format!("{name}={value}"));
        } else {
            out.push(name.clone());
            out.push(value);
        }
    }
    out
}

/// A command line for the command at `path`. `complete` says how likely an argument that the
/// command requires is to be given, in a hundred.
fn line(
    rng: &mut Rng,
    root: &Command,
    path: &[String],
    at: &Command,
    complete: usize,
) -> Vec<String> {
    let globals: Vec<&Arg> = root
        .get_arguments()
        .filter(|arg| arg.is_global_set())
        .collect();
    let mut out = vec!["swarmops".to_owned()];
    let some_globals = |rng: &mut Rng, out: &mut Vec<String>| {
        for arg in &globals {
            if rng.chance(8) {
                out.extend(words(rng, arg));
            }
        }
    };
    some_globals(rng, &mut out);
    out.extend(path.iter().cloned());
    let grouped: Vec<&str> = at
        .get_groups()
        .filter(|group| group.is_required_set())
        .map(|group| {
            let members: Vec<&str> = group.get_args().map(clap::Id::as_str).collect();
            *rng.pick(&members)
        })
        .collect();
    let mut options = Vec::new();
    let mut positionals = Vec::new();
    for arg in at.get_arguments().filter(|arg| !arg.is_global_set()) {
        let wanted = arg.is_required_set() || grouped.contains(&arg.get_id().as_str());
        let given = if wanted {
            rng.chance(complete)
        } else {
            rng.chance(14)
        };
        if !given {
            continue;
        }
        let words = words(rng, arg);
        if arg.is_positional() {
            if arg.is_last_set() && rng.chance(70) {
                positionals.push("--".to_owned());
            }
            positionals.extend(words);
        } else {
            options.push(words);
        }
    }
    for index in (1..options.len()).rev() {
        options.swap(index, rng.below(index + 1));
    }
    let options: Vec<String> = options.into_iter().flatten().collect();
    if rng.chance(50) {
        out.extend(options);
        out.extend(positionals);
    } else {
        out.extend(positionals);
        out.extend(options);
    }
    some_globals(rng, &mut out);
    if rng.chance(10) {
        let odd = [
            "--nope",
            "-h",
            "--help",
            "-V",
            "--version",
            "extra",
            "--",
            "-",
            "--json=1",
        ];
        let place = 1 + rng.below(out.len());
        out.insert(place, (*rng.pick(&odd)).to_owned());
    }
    if rng.chance(4) && out.len() > 1 {
        out.remove(1 + rng.below(out.len() - 1));
    }
    if rng.chance(4) && out.len() > 1 {
        let word = out[1 + rng.below(out.len() - 1)].clone();
        out.push(word);
    }
    out
}

/// What a call gave, or that it panicked.
fn guarded(call: impl FnOnce() -> String) -> String {
    catch_unwind(AssertUnwindSafe(call)).unwrap_or_else(|_| "panicked".to_owned())
}

/// An error as text: its kind and all it prints.
fn refusal(error: &clap::Error) -> String {
    format!("Err {:?}\n{}", error.kind(), error.render())
}

/// What a command line parses to.
fn parsed<P: Parser + Debug>(args: &[String]) -> (bool, String) {
    match P::try_parse_from(args) {
        Ok(value) => (true, format!("Ok {value:?}")),
        Err(error) => (false, refusal(&error)),
    }
}

/// What the value of the line `first` is after an update by the line `second`.
fn updated<P: Parser + Debug>(first: &[String], second: &[String]) -> Option<(bool, String)> {
    let mut value = P::try_parse_from(first).ok()?;
    let outcome = guarded(|| match value.try_update_from(second) {
        Ok(()) => "Ok".to_owned(),
        Err(error) => refusal(&error),
    });
    Some((outcome == "Ok", format!("{outcome}\n{value:?}")))
}

/// The values of an enum and what each is called.
fn values<T: ValueEnum + Debug>() -> String {
    let rows: Vec<String> = T::value_variants()
        .iter()
        .map(|value| format!("{value:?} {:?}", value.to_possible_value()))
        .collect();
    let read: Vec<String> = ["merge", "MERGE", "git_hub", "github", "", "x"]
        .iter()
        .map(|text| {
            format!(
                "{:?} {:?}",
                T::from_str(text, false),
                T::from_str(text, true)
            )
        })
        .collect();
    format!("{rows:?} {read:?}")
}

/// Notes one comparison, and prints the first few that differ.
fn compare(count: &mut (usize, usize), what: &str, real: &str, mine: &str) {
    count.0 += 1;
    if real != mine {
        count.1 += 1;
        if count.1 <= 5 {
            let at = real
                .lines()
                .zip(mine.lines())
                .position(|(real, mine)| real != mine)
                .unwrap_or(0);
            let show = |text: &str| text.lines().skip(at).take(3).collect::<Vec<_>>().join("\n");
            eprintln!(
                "DIFFERENT {what} at line {at}:\n real: {}\n mine: {}",
                show(real),
                show(mine)
            );
        }
    }
}

/// Compares the values of the enums named, one name in both modules.
macro_rules! compare_values {
    ($count:expr, $($name:ident),* $(,)?) => {
        $(compare(
            $count,
            concat!("values of ", stringify!($name)),
            &values::<real::$name>(),
            &values::<mine::$name>(),
        );)*
    };
}

/// Compares the subcommand names the enums named know, and the commands they build alone.
macro_rules! compare_subcommands {
    ($count:expr, $names:expr, $($name:ident),* $(,)?) => {
        $(
            let known = |has: fn(&str) -> bool| {
                let known: Vec<&String> = $names.iter().filter(|name| has(name.as_str())).collect();
                format!("{known:?}")
            };
            compare(
                $count,
                concat!("subcommands of ", stringify!($name)),
                &known(<real::$name as Subcommand>::has_subcommand),
                &known(<mine::$name as Subcommand>::has_subcommand),
            );
            let alone = |augment: fn(Command) -> Command| {
                neutral(&format!("{:#?}", augment(Command::new("alone"))))
            };
            compare(
                $count,
                concat!("commands of ", stringify!($name)),
                &alone(<real::$name as Subcommand>::augment_subcommands),
                &alone(<mine::$name as Subcommand>::augment_subcommands),
            );
            compare(
                $count,
                concat!("commands for update of ", stringify!($name)),
                &alone(<real::$name as Subcommand>::augment_subcommands_for_update),
                &alone(<mine::$name as Subcommand>::augment_subcommands_for_update),
            );
        )*
    };
}

/// Compares the groups the structs named are, and the arguments they add alone.
macro_rules! compare_args {
    ($count:expr, $($name:ident),* $(,)?) => {
        $(
            compare(
                $count,
                concat!("group of ", stringify!($name)),
                &format!("{:?}", <real::$name as Args>::group_id()),
                &format!("{:?}", <mine::$name as Args>::group_id()),
            );
            let alone = |augment: fn(Command) -> Command| {
                neutral(&format!("{:#?}", augment(Command::new("alone"))))
            };
            compare(
                $count,
                concat!("arguments of ", stringify!($name)),
                &alone(<real::$name as Args>::augment_args),
                &alone(<mine::$name as Args>::augment_args),
            );
            compare(
                $count,
                concat!("arguments for update of ", stringify!($name)),
                &alone(<real::$name as Args>::augment_args_for_update),
                &alone(<mine::$name as Args>::augment_args_for_update),
            );
        )*
    };
}

#[test]
fn the_commands_and_their_screens_are_the_same() {
    let mut count = (0, 0);
    let pairs = [
        (real::Cli::command(), mine::Cli::command()),
        (
            real::Cli::command_for_update(),
            mine::Cli::command_for_update(),
        ),
        (real::help_screen(None, &[]), mine::help_screen(None, &[])),
    ];
    for (real, mine) in pairs {
        let (real, mine) = (screens(real), screens(mine));
        assert_eq!(real.len(), mine.len());
        for ((what, real), (_, mine)) in real.iter().zip(&mine) {
            compare(&mut count, what, real, mine);
        }
    }
    let mut built = real::Cli::command();
    built.build();
    let mut all = Vec::new();
    walk(&built, &mut Vec::new(), &mut all);
    let mut names: Vec<String> = all
        .iter()
        .filter_map(|(path, _)| path.last().cloned())
        .collect();
    names.extend([
        String::new(),
        "nope".to_owned(),
        "Init".to_owned(),
        "help".to_owned(),
    ]);
    compare_values!(
        &mut count,
        AutoArg,
        PrepareWait,
        HookKind,
        StatusAfterArg,
        SideArg,
        LandModeArg,
        StageArg,
        OutcomeArg,
        SelectionArg,
        ModeArg,
        HookVerb,
        DiffFormatArg,
        LossyArg,
        ForgeArg,
        Gitlinks
    );
    compare_subcommands!(
        &mut count,
        names,
        Command,
        BlobCommand,
        WsCommand,
        RefCommand,
        QueueCommand,
        GitCommand,
        CheckCommand,
        RemoteCommand,
        AuthCommand,
        SyncCommand,
        OpCommand
    );
    compare_args!(
        &mut count,
        Cli,
        Global,
        ServeArgs,
        WsAt,
        WsAfter,
        DiffArgs,
        RunsArgs,
        PlanArgs,
        ChangedArgs
    );
    println!("{} facts compared, {} different", count.0, count.1);
    assert_eq!(count.1, 0);
}

#[test]
fn command_lines_parse_the_same() {
    let mut built = real::Cli::command();
    built.build();
    let mut all = Vec::new();
    walk(&built, &mut Vec::new(), &mut all);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut count = (0, 0);
    let (mut accepted, mut refused) = (0, 0);
    let mut lines = Vec::new();
    for round in 0..8000 {
        let (path, at) = &all[round % all.len()];
        let complete = if round % 3 == 0 { 70 } else { 100 };
        lines.push(line(&mut rng, &built, path, at, complete));
    }
    for line in &lines {
        let (ok, real) = parsed::<real::Cli>(line);
        let (_, mine) = parsed::<mine::Cli>(line);
        if ok {
            accepted += 1;
        } else {
            refused += 1;
        }
        compare(&mut count, &format!("{line:?}"), &real, &mine);
    }
    let good: Vec<&Vec<String>> = lines
        .iter()
        .filter(|line| real::Cli::try_parse_from(*line).is_ok())
        .collect();
    let (mut updates, mut updates_ok) = (0, 0);
    for round in 0..4000 {
        let first = good[round % good.len()];
        let second = if rng.chance(50) {
            // The same command, with some of its arguments.
            let (path, at) = all
                .iter()
                .filter(|(path, _)| {
                    !path.is_empty()
                        && first
                            .windows(path.len())
                            .any(|part| part == path.as_slice())
                })
                .max_by_key(|(path, _)| path.len())
                .unwrap_or(&all[0]);
            line(&mut rng, &built, path, at, 30)
        } else {
            let (path, at) = rng.pick(&all);
            line(&mut rng, &built, path, at, 60)
        };
        let Some((ok, real)) = updated::<real::Cli>(first, &second) else {
            continue;
        };
        let (_, mine) = updated::<mine::Cli>(first, &second).expect("the first line parses");
        updates += 1;
        updates_ok += usize::from(ok);
        compare(
            &mut count,
            &format!("{first:?} then {second:?}"),
            &real,
            &mine,
        );
    }
    println!(
        "{} lines parsed ({accepted} accepted, {refused} refused), {updates} updates \
         ({updates_ok} applied), {} results compared, {} different",
        lines.len(),
        count.0,
        count.1
    );
    assert!(accepted > 1000 && refused > 1000 && updates_ok > 300);
    assert_eq!(count.1, 0);
}

/// `src/mine.rs` is what the expander writes for `crates/swarmops-cli/src/cli.rs` as it is now,
/// byte for byte, and the expander leaves it as it is.
#[test]
fn the_expansion_is_current_and_stable() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../crates/swarmops-cli/src/cli.rs"
    );
    let real = std::fs::read_to_string(path).expect("cli.rs reads");
    let mine = include_str!("../src/mine.rs");
    let expanded = swarmops_expand::expand(&real).expect("the command line expands");
    assert!(
        expanded == mine,
        "src/mine.rs is not what the expander writes for crates/swarmops-cli/src/cli.rs: \
         `just rattle-expand-write` writes it again"
    );
    assert!(
        swarmops_expand::expand(mine).expect("the output expands") == mine,
        "the expander changes its own output"
    );
    assert!(!mine.contains("derive(Parser") && !mine.contains("#[arg("));
}

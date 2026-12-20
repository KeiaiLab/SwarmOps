//! Benchmarks: the part of the `criterion` crate's interface that SwarmOps' benches call, for
//! the Rattle build. A bench program's `main` ([`criterion_main!`]) reads its arguments as
//! criterion's does and runs in the same mode:
//!
//! - with `--bench` alone (`cargo bench`), it measures each benchmark and prints its time;
//! - with `--test`, or with neither `--bench` nor `--test` (`cargo test --benches`), it runs
//!   each benchmark's routine once, between the lines `Testing <id>` and `Success`;
//! - with `--list`, it prints `<id>: benchmark` for each benchmark and runs none;
//! - with `--profile-time <seconds>`, it runs each benchmark's routine for about that long,
//!   and reports nothing but its end.
//!
//! A first argument that is no option is a filter: a benchmark runs only when its id
//! (`<group>/<function>` or `<group>/<function>/<parameter>`) holds it, or equals it with
//! `--exact`; `--ignored` runs none. The other options criterion takes, the flags Cargo's own
//! test harness takes among them, are accepted, and those this shim has no use for change
//! nothing.
//!
//! How it differs from criterion:
//!
//! - A filter is plain text, with `^` and `$` at its ends alone: criterion reads a regular
//!   expression, and this shim refuses a filter that holds any other of a regular
//!   expression's special characters.
//! - It measures without statistics: after the warm-up it takes the samples criterion would
//!   (a linear or a flat series of iteration counts), and prints the lowest, the median and the
//!   highest time per iteration among them, where criterion prints a confidence interval. It
//!   saves no baseline, compares with none and draws no plot.
//! - `--quick`, the baselines, `--nresamples`, the levels and thresholds, the plotting
//!   backends, the output formats and the colours are accepted and change nothing.
//! - [`Criterion`] and [`Bencher`] take no measurement parameter: wall time is the one
//!   measurement. [`Criterion::configure_from`] is this shim's own.

use std::fmt;
use std::hint::black_box;
use std::marker::PhantomData;
use std::time::{Duration, Instant};

/// What a benchmark measures.
pub mod measurement {
    /// Wall-clock time, the one measurement this shim takes.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct WallTime;
}

use measurement::WallTime;

/// The exit status of a program given arguments it cannot read, as criterion's parser ends.
const USAGE_STATUS: i32 = 2;

/// The width criterion gives a benchmark's id before its time.
const ID_WIDTH: usize = 24;

/// The default number of samples, warm-up time and measurement time.
const SAMPLE_SIZE: usize = 100;
const WARM_UP: Duration = Duration::from_secs(3);
const MEASUREMENT: Duration = Duration::from_secs(5);

/// The fewest samples a group may ask for.
const MIN_SAMPLES: usize = 10;

/// How a benchmark's iteration counts grow from one sample to the next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SamplingMode {
    /// Linear unless that would take far longer than the measurement time, then flat.
    Auto,
    /// Sample `i` (from 1) runs `i` times as many iterations as the first.
    Linear,
    /// Every sample runs as many iterations.
    Flat,
}

/// How many inputs [`Bencher::iter_batched`] makes before it times their routines.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BatchSize {
    /// Inputs small enough to make a tenth of a sample's at once.
    SmallInput,
    /// Larger inputs: a thousandth of a sample's at once.
    LargeInput,
    /// One input at a time.
    PerIteration,
    /// The sample's inputs in this many batches.
    NumBatches(u64),
    /// This many inputs at a time.
    NumIterations(u64),
}

impl BatchSize {
    /// The inputs per batch of a sample of `iters` iterations.
    fn per_batch(self, iters: u64) -> u64 {
        match self {
            BatchSize::SmallInput => iters.div_ceil(10),
            BatchSize::LargeInput => iters.div_ceil(1000),
            BatchSize::PerIteration => 1,
            BatchSize::NumBatches(batches) => iters.div_ceil(batches),
            BatchSize::NumIterations(size) => size,
        }
    }
}

/// What one iteration of a group's benchmarks processes, for a rate beside the time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Throughput {
    /// Bytes per iteration.
    Bytes(u64),
    /// Elements per iteration.
    Elements(u64),
}

/// A benchmark's name within its group: a function's name and a parameter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BenchmarkId {
    function: String,
    parameter: String,
}

impl BenchmarkId {
    /// The id `<function_name>/<parameter>`.
    #[must_use]
    pub fn new<S: Into<String>, P: fmt::Display>(function_name: S, parameter: P) -> BenchmarkId {
        BenchmarkId {
            function: function_name.into(),
            parameter: parameter.to_string(),
        }
    }
}

/// What names a benchmark within its group: a [`BenchmarkId`], or a string for a function's name
/// alone.
pub trait IntoBenchmarkId {
    /// The name, as the id shows it after the group's name.
    fn into_name(self) -> String;
}

impl IntoBenchmarkId for BenchmarkId {
    fn into_name(self) -> String {
        format!("{}/{}", self.function, self.parameter)
    }
}

impl IntoBenchmarkId for &str {
    fn into_name(self) -> String {
        self.to_owned()
    }
}

impl IntoBenchmarkId for &String {
    fn into_name(self) -> String {
        self.clone()
    }
}

impl IntoBenchmarkId for String {
    fn into_name(self) -> String {
        self
    }
}

/// What the program does with the benchmarks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// Measure them.
    Benchmark,
    /// Run each routine once.
    Test,
    /// Name them; `true` with `--format terse`, which prints no line between groups.
    List(bool),
    /// Run each routine for about this long.
    Profile(Duration),
}

/// Which benchmarks run.
#[derive(Clone, Debug)]
enum Filter {
    /// All of them.
    All,
    /// None.
    Nothing,
    /// Those whose id holds the text: at its start, at its end, or both, as the flags say.
    Text {
        text: String,
        start: bool,
        end: bool,
    },
    /// The one whose id is this.
    Exact(String),
}

impl Filter {
    /// Whether the benchmark of id `id` runs.
    fn matches(&self, id: &str) -> bool {
        match self {
            Filter::All => true,
            Filter::Nothing => false,
            Filter::Text { text, start, end } => match (start, end) {
                (false, false) => id.contains(text.as_str()),
                (true, false) => id.starts_with(text.as_str()),
                (false, true) => id.ends_with(text.as_str()),
                (true, true) => id == text.as_str(),
            },
            Filter::Exact(exact) => id == exact.as_str(),
        }
    }

    /// The filter a command line's text asks for, or why this shim cannot take it.
    fn text(filter: &str) -> Result<Filter, String> {
        let (start, rest) = match filter.strip_prefix('^') {
            Some(rest) => (true, rest),
            None => (false, filter),
        };
        let (end, rest) = match rest.strip_suffix('$') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        if rest
            .chars()
            .any(|letter| SPECIAL.chars().any(|special| special == letter))
        {
            return Err(format!(
                "the filter '{filter}' is a regular expression: this criterion takes plain text, \
                 with ^ and $ at its ends alone"
            ));
        }
        Ok(Filter::Text {
            text: rest.to_owned(),
            start,
            end,
        })
    }
}

/// The characters of a regular expression that a filter of this shim may not hold.
const SPECIAL: &str = ".*+?()[]{}|\\^$";

/// The settings a group or the command line gives a benchmark, each `None` where it gives none.
#[derive(Clone, Copy, Debug, Default)]
struct Settings {
    sample_size: Option<usize>,
    warm_up: Option<Duration>,
    measurement: Option<Duration>,
    sampling: Option<SamplingMode>,
}

impl Settings {
    /// These settings, each one missing taken from `defaults`.
    fn or(self, defaults: Settings) -> Settings {
        Settings {
            sample_size: self.sample_size.or(defaults.sample_size),
            warm_up: self.warm_up.or(defaults.warm_up),
            measurement: self.measurement.or(defaults.measurement),
            sampling: self.sampling.or(defaults.sampling),
        }
    }
}

/// The options of criterion's command line that take a value, by their long names, with their
/// short ones and the values each allows, between spaces (none listed: any).
const VALUED: [(&str, Option<char>, &str); 16] = [
    ("color", Some('c'), "auto always never"),
    ("save-baseline", Some('s'), ""),
    ("baseline", Some('b'), ""),
    ("baseline-lenient", None, ""),
    ("format", None, "pretty terse"),
    ("profile-time", None, ""),
    ("load-baseline", None, ""),
    ("sample-size", None, ""),
    ("warm-up-time", None, ""),
    ("measurement-time", None, ""),
    ("nresamples", None, ""),
    ("noise-threshold", None, ""),
    ("confidence-level", None, ""),
    ("significance-level", None, ""),
    ("plotting-backend", None, "gnuplot plotters"),
    ("output-format", None, "criterion bencher"),
];

/// The flags of criterion's command line, by their long names, with their short ones.
const FLAGS: [(&str, Option<char>); 14] = [
    ("verbose", Some('v')),
    ("quiet", None),
    ("noplot", Some('n')),
    ("discard-baseline", None),
    ("list", None),
    ("ignored", None),
    ("exact", None),
    ("quick", None),
    ("test", None),
    ("bench", None),
    ("nocapture", None),
    ("show-output", None),
    ("include-ignored", None),
    ("version", Some('V')),
];

/// The pairs of options that cannot be given together.
const CONFLICTS: [(&str, &str); 11] = [
    ("list", "test"),
    ("list", "profile-time"),
    ("test", "profile-time"),
    ("quiet", "verbose"),
    ("quick", "sample-size"),
    ("discard-baseline", "save-baseline"),
    ("discard-baseline", "baseline"),
    ("discard-baseline", "baseline-lenient"),
    ("baseline", "save-baseline"),
    ("baseline", "baseline-lenient"),
    ("baseline-lenient", "save-baseline"),
];

/// What the help prints.
const HELP: &str = "A benchmark program, built with the criterion shim of SwarmOps' Rattle build.

Usage: <program> [OPTIONS] [FILTER]

Arguments:
  [FILTER]  Skip benchmarks whose names do not contain FILTER (plain text, ^ and $ at its ends)

Options:
      --bench                     Measure the benchmarks (as cargo bench asks)
      --test                      Run each benchmark once, measuring nothing
      --list                      List all benchmarks
      --format <FORMAT>           The list's format [pretty, terse]
      --exact                     Run the benchmark whose name is FILTER
      --ignored                   Run no benchmark
      --profile-time <SECONDS>    Run each benchmark for about this long, reporting nothing
      --sample-size <N>           The default number of samples
      --warm-up-time <SECONDS>    The default warm-up time
      --measurement-time <SECONDS>  The default measurement time
  -h, --help                      Print help

The other options of criterion are accepted and change nothing.
To test that the benchmarks work, run them with --test.
";

/// A command line, read.
#[derive(Debug, Default)]
struct Arguments {
    /// The long names of the flags given.
    flags: Vec<String>,
    /// The long names of the options given with a value, and the values.
    values: Vec<(String, String)>,
    /// The filter.
    filter: Option<String>,
}

impl Arguments {
    /// Whether the flag of long name `name` was given.
    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|given| given.as_str() == name)
    }

    /// The value of the option of long name `name`, the last given.
    fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(given, _)| given.as_str() == name)
            .map(|(_, value)| value.as_str())
    }

    /// Whether the option of long name `name` was given, as a flag or with a value.
    fn given(&self, name: &str) -> bool {
        self.flag(name) || self.value(name).is_some()
    }

    /// The value of option `name` as a number of seconds, if given.
    fn seconds(&self, name: &str) -> Result<Option<f64>, String> {
        self.value(name)
            .map(|value| {
                value
                    .parse::<f64>()
                    .map_err(|_| format!("invalid value '{value}' for '--{name}': not a number"))
            })
            .transpose()
    }

    /// Reads `words`, the program's arguments after its name. `Ok(None)` asks for the help.
    fn read(words: Vec<String>) -> Result<Option<Arguments>, String> {
        let mut read = Arguments::default();
        let mut words = words.into_iter();
        let mut positional_only = false;
        while let Some(word) = words.next() {
            if positional_only || word == "-" || !word.starts_with('-') {
                if let Some(first) = &read.filter {
                    return Err(format!(
                        "unexpected argument '{word}' found after the filter '{first}'"
                    ));
                }
                read.filter = Some(word);
                continue;
            }
            if word == "--" {
                positional_only = true;
                continue;
            }
            if word == "-h" || word == "--help" {
                return Ok(None);
            }

            // 1. The option's long name, and a value written in the same word.
            let (name, inline) = if let Some(long) = word.strip_prefix("--") {
                match long.split_once('=') {
                    Some((name, value)) => (Self::long(name)?, Some(value.to_owned())),
                    None => (Self::long(long)?, None),
                }
            } else {
                let mut letters = word.chars().skip(1);
                let letter = letters.next().unwrap_or('-');
                let rest: String = letters.collect();
                (
                    Self::short(letter)
                        .ok_or_else(|| format!("unexpected argument '{word}' found"))?,
                    Some(rest).filter(|rest| !rest.is_empty()),
                )
            };

            // 2. A flag, or an option and its value.
            match VALUED.iter().find(|(long, _, _)| *long == name) {
                None => {
                    if inline.is_some() {
                        return Err(format!("unexpected value for the flag '--{name}'"));
                    }
                    read.flags.push(name.to_owned());
                }
                Some((_, _, allowed)) => {
                    let value = inline
                        .or_else(|| words.next())
                        .ok_or_else(|| format!("a value is required for '--{name}'"))?;
                    if !allowed.is_empty() && !allowed.split(' ').any(|one| one == value.as_str()) {
                        return Err(format!(
                            "invalid value '{value}' for '--{name}': possible values are {}",
                            allowed.replace(' ', ", ")
                        ));
                    }
                    read.values.push((name.to_owned(), value));
                }
            }
        }

        // 3. What cannot go together.
        for (one, other) in CONFLICTS {
            if read.given(one) && read.given(other) {
                return Err(format!(
                    "the argument '--{one}' cannot be used with '--{other}'"
                ));
            }
        }
        if read.given("load-baseline") && !read.given("baseline") {
            return Err("the argument '--load-baseline' requires '--baseline'".to_owned());
        }
        Ok(Some(read))
    }

    /// The option of long name or alias `name`, by its long name.
    fn long(name: &str) -> Result<&'static str, String> {
        let name = if name == "colour" { "color" } else { name };
        VALUED
            .iter()
            .map(|(long, _, _)| *long)
            .chain(FLAGS.iter().map(|(long, _)| *long))
            .find(|long| *long == name)
            .ok_or_else(|| format!("unexpected argument '--{name}' found"))
    }

    /// The option of short name `letter`, by its long name.
    fn short(letter: char) -> Option<&'static str> {
        VALUED
            .iter()
            .map(|(long, short, _)| (*long, *short))
            .chain(FLAGS.iter().copied())
            .find(|(_, short)| *short == Some(letter))
            .map(|(long, _)| long)
    }
}

/// Runs benchmarks, in groups, as the command line asks.
#[derive(Debug)]
pub struct Criterion {
    /// The settings of a benchmark whose group gives none.
    defaults: Settings,
    mode: Mode,
    filter: Filter,
}

impl Default for Criterion {
    /// Measures every benchmark, with 100 samples, a warm-up of 3 seconds and a measurement of 5.
    fn default() -> Criterion {
        Criterion {
            defaults: Settings {
                sample_size: Some(SAMPLE_SIZE),
                warm_up: Some(WARM_UP),
                measurement: Some(MEASUREMENT),
                sampling: Some(SamplingMode::Auto),
            },
            mode: Mode::Benchmark,
            filter: Filter::All,
        }
    }
}

impl Criterion {
    /// This runner, set as the program's arguments ask. Arguments it cannot read end the
    /// program with a message and the status 2, and `--help` prints the help and ends it.
    #[must_use]
    pub fn configure_from_args(self) -> Criterion {
        self.configure_from(std::env::args().skip(1))
    }

    /// This runner, set as `arguments` (the words after a program's name) ask, as
    /// [`Criterion::configure_from_args`] sets it from the program's own.
    #[must_use]
    pub fn configure_from<I: IntoIterator<Item = String>>(self, arguments: I) -> Criterion {
        match self.configured(arguments.into_iter().collect()) {
            Ok(Some(configured)) => configured,
            Ok(None) => {
                print!("{HELP}");
                std::process::exit(0);
            }
            Err(message) => {
                eprintln!("error: {message}\n\nFor more information, try '--help'.");
                std::process::exit(USAGE_STATUS);
            }
        }
    }

    /// This runner, set as `words` ask; `Ok(None)` asks for the help.
    fn configured(mut self, words: Vec<String>) -> Result<Option<Criterion>, String> {
        let Some(read) = Arguments::read(words)? else {
            return Ok(None);
        };

        // 1. The mode: a test unless --bench alone, as Cargo runs a bench program.
        let test = read.flag("test") || !read.flag("bench");
        self.mode = if read.flag("list") {
            Mode::List(read.value("format") == Some("terse"))
        } else if test {
            Mode::Test
        } else if let Some(seconds) = read.seconds("profile-time")? {
            if seconds < 1.0 {
                eprintln!("Profile time must be at least one second.");
                std::process::exit(1);
            }
            Mode::Profile(Duration::from_secs_f64(seconds))
        } else {
            Mode::Benchmark
        };

        // 2. The filter.
        self.filter = if read.flag("ignored") {
            Filter::Nothing
        } else {
            match &read.filter {
                None => Filter::All,
                Some(filter) if read.flag("exact") => Filter::Exact(filter.clone()),
                Some(filter) => Filter::text(filter)?,
            }
        };

        // 3. The defaults the command line changes.
        if let Some(size) = read.value("sample-size") {
            let size = size
                .parse::<usize>()
                .map_err(|_| format!("invalid value '{size}' for '--sample-size'"))?;
            self.defaults.sample_size = Some(size);
        }
        if let Some(seconds) = read.seconds("warm-up-time")? {
            self.defaults.warm_up = Some(Duration::from_secs_f64(seconds));
        }
        if let Some(seconds) = read.seconds("measurement-time")? {
            self.defaults.measurement = Some(Duration::from_secs_f64(seconds));
        }
        Ok(Some(self))
    }

    /// A group of benchmarks named `group_name`, which names each of its benchmarks' ids first.
    ///
    /// # Panics
    ///
    /// If the name is empty.
    pub fn benchmark_group<S: Into<String>>(&mut self, group_name: S) -> BenchmarkGroup<'_> {
        let name = group_name.into();
        assert!(!name.is_empty(), "Group name must not be empty.");
        BenchmarkGroup {
            criterion: self,
            name,
            settings: Settings::default(),
            throughput: None,
            ids: Vec::new(),
            any_ran: false,
            measurement: PhantomData,
        }
    }

    /// What criterion prints after every group has run: nothing, in this shim.
    pub fn final_summary(&self) {
        let _ = self;
    }
}

/// Benchmarks that share a name and settings: each runs, or is listed or measured, as it is
/// added.
pub struct BenchmarkGroup<'a, M = WallTime> {
    criterion: &'a mut Criterion,
    name: String,
    settings: Settings,
    throughput: Option<Throughput>,
    /// The ids of the benchmarks added so far.
    ids: Vec<String>,
    /// Whether the filter let one of them run.
    any_ran: bool,
    measurement: PhantomData<M>,
}

impl BenchmarkGroup<'_> {
    /// Takes `n` samples of each benchmark.
    ///
    /// # Panics
    ///
    /// If `n` is under 10.
    pub fn sample_size(&mut self, n: usize) -> &mut Self {
        assert!(
            n >= MIN_SAMPLES,
            "sample size must be at least {MIN_SAMPLES}"
        );
        self.settings.sample_size = Some(n);
        self
    }

    /// Runs each benchmark for about `duration` before it is measured.
    ///
    /// # Panics
    ///
    /// If `duration` is zero.
    pub fn warm_up_time(&mut self, duration: Duration) -> &mut Self {
        assert!(duration > Duration::ZERO, "warm-up time must be positive");
        self.settings.warm_up = Some(duration);
        self
    }

    /// Measures each benchmark for about `duration`.
    ///
    /// # Panics
    ///
    /// If `duration` is zero.
    pub fn measurement_time(&mut self, duration: Duration) -> &mut Self {
        assert!(
            duration > Duration::ZERO,
            "measurement time must be positive"
        );
        self.settings.measurement = Some(duration);
        self
    }

    /// Grows the samples' iteration counts as `mode` says.
    pub fn sampling_mode(&mut self, mode: SamplingMode) -> &mut Self {
        self.settings.sampling = Some(mode);
        self
    }

    /// Prints a rate beside each benchmark's time, of what one iteration processes.
    pub fn throughput(&mut self, throughput: Throughput) -> &mut Self {
        self.throughput = Some(throughput);
        self
    }

    /// Adds the benchmark `id`, whose routine `f` runs under a [`Bencher`], and runs it (once,
    /// or long enough to be measured) or lists it, as the program was asked, if the filter lets
    /// it.
    ///
    /// # Panics
    ///
    /// If the group has a benchmark of that id already, or `f` returns without calling one of
    /// the bencher's `iter` methods.
    pub fn bench_function<I: IntoBenchmarkId, F: FnMut(&mut Bencher)>(
        &mut self,
        id: I,
        mut f: F,
    ) -> &mut Self {
        let id = format!("{}/{}", self.name, id.into_name());
        assert!(
            !self.ids.contains(&id),
            "Benchmark IDs must be unique within a group. Encountered duplicated benchmark ID {id}"
        );
        let runs = self.criterion.filter.matches(&id);
        self.any_ran |= runs;
        if runs {
            let settings = self.settings.or(self.criterion.defaults);
            match self.criterion.mode {
                Mode::List(_) => println!("{id}: benchmark"),
                Mode::Test => {
                    println!("Testing {id}");
                    Bencher::run(&mut f, 1);
                    println!("Success");
                }
                Mode::Profile(duration) => profile(&id, &mut f, duration),
                Mode::Benchmark => measure(&id, &mut f, settings, self.throughput),
            }
        }
        self.ids.push(id);
        self
    }

    /// Ends the group.
    pub fn finish(self) {
        drop(self);
    }
}

impl<M> Drop for BenchmarkGroup<'_, M> {
    /// Ends the group: a line, after a group of which a benchmark ran, but in a terse list.
    fn drop(&mut self) {
        if self.any_ran && self.criterion.mode != Mode::List(true) {
            println!();
        }
    }
}

/// Times a benchmark's routine: a benchmark's function calls one of its `iter` methods, which
/// runs the routine as many times as the sample asks.
#[derive(Debug)]
pub struct Bencher {
    /// The iterations of this sample.
    iters: u64,
    /// The time the routine took, as measured.
    measured: Duration,
    /// The wall time of the `iter` call, setups included.
    wall: Duration,
    /// Whether an `iter` method was called.
    iterated: bool,
}

impl Bencher {
    /// Calls `f` with a bencher of `iters` iterations, and gives the bencher back.
    ///
    /// # Panics
    ///
    /// If `f` called none of the bencher's `iter` methods.
    fn run<F: FnMut(&mut Bencher)>(f: &mut F, iters: u64) -> Bencher {
        let mut bencher = Bencher {
            iters,
            measured: Duration::ZERO,
            wall: Duration::ZERO,
            iterated: false,
        };
        f(&mut bencher);
        assert!(
            bencher.iterated,
            "Benchmark function must call Bencher::iter or related method."
        );
        bencher
    }

    /// Times `routine`, called once per iteration.
    // The receiver's type is written out: `&mut self` would make clippy take this `iter` for one
    // that ought to return an iterator, as criterion's does not.
    pub fn iter<O, R: FnMut() -> O>(self: &mut Bencher, mut routine: R) {
        self.iterated = true;
        let started = Instant::now();
        for _ in 0..self.iters {
            black_box(routine());
        }
        self.measured = started.elapsed();
        self.wall = self.measured;
    }

    /// Takes the time `routine` gives for the number of iterations it is given.
    pub fn iter_custom<R: FnMut(u64) -> Duration>(&mut self, mut routine: R) {
        self.iterated = true;
        let started = Instant::now();
        self.measured = routine(self.iters);
        self.wall = started.elapsed();
    }

    /// Times `routine` over inputs that `setup`, untimed, makes, a batch of them at a time as
    /// `size` says.
    ///
    /// # Panics
    ///
    /// If `size` asks for batches of no input.
    pub fn iter_batched<I, O, S: FnMut() -> I, R: FnMut(I) -> O>(
        &mut self,
        mut setup: S,
        mut routine: R,
        size: BatchSize,
    ) {
        self.iterated = true;
        let per_batch = size.per_batch(self.iters);
        assert!(per_batch != 0, "Batch size must not be zero.");
        let started = Instant::now();
        self.measured = Duration::ZERO;
        let mut done = 0;
        while done < self.iters {
            let batch = per_batch.min(self.iters - done);
            let inputs: Vec<I> = (0..batch).map(|_| black_box(setup())).collect();
            let timed = Instant::now();
            let outputs: Vec<O> = inputs.into_iter().map(&mut routine).collect();
            self.measured += timed.elapsed();
            drop(black_box(outputs));
            done += batch;
        }
        self.wall = started.elapsed();
    }
}

/// Runs `f` with growing iteration counts until `how_long` has passed: the iterations run and
/// the time they took, as measured.
fn warm_up<F: FnMut(&mut Bencher)>(f: &mut F, how_long: Duration) -> (u64, Duration) {
    let started = Instant::now();
    let (mut iters, mut total, mut measured) = (1_u64, 0_u64, Duration::ZERO);
    loop {
        let bencher = Bencher::run(f, iters);
        total += iters;
        measured += bencher.measured;
        if started.elapsed() >= how_long {
            return (total, measured);
        }
        iters = iters.saturating_mul(2);
    }
}

/// Picoseconds per iteration, of `iters` that took `took`.
fn per_iteration(took: Duration, iters: u64) -> u128 {
    took.as_nanos() * 1000 / u128::from(iters.max(1))
}

/// The iteration counts of the samples of a benchmark whose iteration takes `picos`
/// picoseconds, as `settings` ask.
fn sample_iters(picos: u128, settings: Settings) -> Vec<u64> {
    let samples = settings.sample_size.unwrap_or(SAMPLE_SIZE);
    let target = settings.measurement.unwrap_or(MEASUREMENT).as_nanos() * 1000;
    let picos = picos.max(1);
    let n = u128::try_from(samples).unwrap_or(u128::MAX);
    let linear_total = n * (n + 1) / 2;
    let flat = match settings.sampling.unwrap_or(SamplingMode::Auto) {
        SamplingMode::Flat => true,
        SamplingMode::Linear => false,
        SamplingMode::Auto => picos * linear_total > 2 * target,
    };
    let at_least_one = |count: u128| u64::try_from(count.max(1)).unwrap_or(u64::MAX);
    if flat {
        let each = at_least_one(target / (picos * n));
        vec![each; samples]
    } else {
        let step = at_least_one(target.div_ceil(picos * linear_total));
        (1..=u64::try_from(samples).unwrap_or(u64::MAX))
            .map(|i| step.saturating_mul(i))
            .collect()
    }
}

/// Measures the benchmark `id` and prints its time per iteration, and its rate when the group
/// gives a throughput.
fn measure<F: FnMut(&mut Bencher)>(
    id: &str,
    f: &mut F,
    settings: Settings,
    throughput: Option<Throughput>,
) {
    // 1. The warm-up, which gives a first time per iteration.
    let warm = settings.warm_up.unwrap_or(WARM_UP);
    eprintln!(
        "Benchmarking {id}: Warming up for {}",
        time(warm.as_nanos() * 1000)
    );
    let (iters, took) = warm_up(f, warm);
    let plan = sample_iters(per_iteration(took, iters), settings);

    // 2. The samples.
    eprintln!("Benchmarking {id}: Collecting {} samples", plan.len());
    let mut times: Vec<u128> = plan
        .iter()
        .map(|&iters| per_iteration(Bencher::run(f, iters).measured, iters))
        .collect();
    times.sort_unstable();
    let (low, median, high) = (times[0], times[times.len() / 2], times[times.len() - 1]);

    // 3. The report.
    if id.len() >= ID_WIDTH {
        println!("{id}");
        print!("{}", " ".repeat(ID_WIDTH));
    } else {
        print!("{id}{}", " ".repeat(ID_WIDTH - id.len()));
    }
    println!("time:   [{} {} {}]", time(low), time(median), time(high));
    if let Some(throughput) = throughput {
        println!(
            "{}thrpt:  [{} {} {}]",
            " ".repeat(ID_WIDTH),
            rate(throughput, high),
            rate(throughput, median),
            rate(throughput, low)
        );
    }
}

/// Runs the benchmark `id` for about `duration`, and reports nothing but its end.
fn profile<F: FnMut(&mut Bencher)>(id: &str, f: &mut F, duration: Duration) {
    eprintln!(
        "Benchmarking {id}: Profiling for {}",
        time(duration.as_nanos() * 1000)
    );
    let started = Instant::now();
    let (iters, took) = warm_up(f, Duration::from_secs(1).min(duration));
    let left = duration.saturating_sub(started.elapsed()).as_nanos() * 1000;
    let more = left / per_iteration(took, iters).max(1);
    if more > 0 {
        Bencher::run(f, u64::try_from(more).unwrap_or(u64::MAX));
    }
    eprintln!("Benchmarking {id}: Complete (Analysis Disabled)");
}

/// `picos` picoseconds, in the unit that writes it with four digits or more before none.
fn time(picos: u128) -> String {
    const UNITS: [(u128, &str); 5] = [
        (1_000_000_000_000, "s"),
        (1_000_000_000, "ms"),
        (1_000_000, "µs"),
        (1_000, "ns"),
        (1, "ps"),
    ];
    let (size, name) = UNITS
        .iter()
        .copied()
        .find(|(size, _)| picos >= *size)
        .unwrap_or((1, "ps"));
    format!("{} {name}", decimal(picos, size))
}

/// The rate of `throughput` per iteration at `picos` picoseconds an iteration.
fn rate(throughput: Throughput, picos: u128) -> String {
    let (count, base, names) = match throughput {
        Throughput::Bytes(bytes) => (bytes, 1024, ["B/s", "KiB/s", "MiB/s", "GiB/s", "TiB/s"]),
        Throughput::Elements(elements) => (
            elements,
            1000,
            ["elem/s", "Kelem/s", "Melem/s", "Gelem/s", "Telem/s"],
        ),
    };
    // Thousandths of a unit per second, to keep three decimals.
    let per_second = u128::from(count) * 1_000_000_000_000 * 1000 / picos.max(1);
    let mut size: u128 = 1000;
    let mut name = names[0];
    for next in &names[1..] {
        if per_second < size * base {
            break;
        }
        size *= base;
        name = next;
    }
    format!("{} {name}", decimal(per_second, size))
}

/// `value / size` with four significant digits or all its whole ones, truncated.
fn decimal(value: u128, size: u128) -> String {
    let whole = value / size;
    let digits = whole.to_string().len();
    let decimals = 4_usize.saturating_sub(digits);
    if decimals == 0 {
        return whole.to_string();
    }
    let scale = 10_u128.pow(u32::try_from(decimals).unwrap_or(0));
    let fraction = (value % size * scale / size).to_string();
    let zeros = "0".repeat(decimals - fraction.len());
    format!("{whole}.{zeros}{fraction}")
}

/// Defines the function `$name`, which runs the bench functions `$target` (each a
/// `fn(&mut Criterion)`), in order, as the program's arguments ask.
#[macro_export]
macro_rules! criterion_group {
    ($name:ident, $($target:path),+ $(,)?) => {
        /// Runs this group's bench functions, as the program's arguments ask.
        pub fn $name() {
            let mut criterion: $crate::Criterion =
                $crate::Criterion::default().configure_from_args();
            $($target(&mut criterion);)+
        }
    };
}

/// Defines `main`, which runs the groups `$group` (each defined by [`criterion_group!`]).
#[macro_export]
macro_rules! criterion_main {
    ($($group:path),+ $(,)?) => {
        fn main() {
            $($group();)+
            $crate::Criterion::default()
                .configure_from_args()
                .final_summary();
        }
    };
}

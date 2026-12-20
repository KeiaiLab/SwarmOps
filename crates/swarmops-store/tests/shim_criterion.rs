//! The criterion shim of the Rattle build (`rattle/shims/criterion`) against the `criterion`
//! crate it stands in for there. The same benchmarks, defined once (`definitions!`), run under
//! each in a child process of this test binary, which reads the arguments Cargo's test harness
//! is given as the benchmarks' own: what both print and which routines they run, once each in
//! the test mode that `cargo test --benches` asks for, are the same. How the shim measures, lists
//! and filters, which the crate does not do in a test's time, is checked on the shim alone.

#[path = "../../../rattle/shims/criterion/src/lib.rs"]
mod mine;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use swarmops_process::Command;

/// Set in the child processes, to `real` or `shim`: which one runs the benchmarks.
const CHILD: &str = "SHIM_CRITERION_CHILD";

/// The benchmarks both run, as `fn $name(c, group)` over the crate or module `$k`: a group
/// named `group` that runs each of the bencher's routines, then one named `elsewhere`, whose
/// one benchmark a filter of `group` leaves out. Each prints a line `LOG …` when it is called
/// and when its routine or its setup runs.
macro_rules! definitions {
    ($name:ident, $k:ident) => {
        fn $name(c: &mut $k::Criterion, group: &str) {
            let mut first = c.benchmark_group(group);
            first
                .sample_size(10)
                .warm_up_time(Duration::from_millis(1))
                .measurement_time(Duration::from_millis(5))
                .sampling_mode($k::SamplingMode::Flat)
                .throughput($k::Throughput::Elements(3));
            first.bench_function("iter", |b| {
                println!("LOG iter called");
                b.iter(|| println!("LOG iter routine"));
            });
            let owned = String::from("custom");
            first.bench_function(&owned, |b| {
                println!("LOG custom called");
                b.iter_custom(|iters| {
                    println!("LOG custom routine of {iters}");
                    Duration::from_nanos(iters)
                });
            });
            first.bench_function(format!("{owned}_owned"), |b| {
                b.iter_custom(|iters| {
                    println!("LOG custom_owned routine of {iters}");
                    Duration::from_nanos(iters)
                });
            });
            let sizes = [
                ("per_iteration", $k::BatchSize::PerIteration),
                ("small", $k::BatchSize::SmallInput),
                ("large", $k::BatchSize::LargeInput),
                ("batches", $k::BatchSize::NumBatches(2)),
                ("iterations", $k::BatchSize::NumIterations(3)),
            ];
            for (name, size) in sizes {
                first.bench_function($k::BenchmarkId::new("batched", name), |b| {
                    b.iter_batched(
                        || {
                            println!("LOG {name} setup");
                            7
                        },
                        |input| {
                            println!("LOG {name} routine of {input}");
                            input
                        },
                        size,
                    );
                });
            }
            first.finish();

            let mut second = c.benchmark_group("elsewhere");
            second
                .sampling_mode($k::SamplingMode::Linear)
                .sampling_mode($k::SamplingMode::Auto)
                .throughput($k::Throughput::Bytes(5));
            second.bench_function($k::BenchmarkId::new("left_out", 1), |b| {
                println!("LOG left_out called");
                b.iter(|| ());
            });
            second.finish();
        }
    };
}

definitions!(real_definitions, criterion);
definitions!(shim_definitions, mine);

/// The name the test harness knows test `test` of this module by.
fn test_name(test: &str) -> String {
    let module = module_path!().split_once("::").map_or("", |(_, rest)| rest);
    format!("{module}::{test}")
        .trim_start_matches("::")
        .to_owned()
}

/// Run as a child (`CHILD` set): the benchmarks, as the arguments of this process ask, under the
/// crate or the shim. Their first group has this test's name, which the harness's filter, the
/// first argument, names too.
#[test]
fn criterion_child() {
    let Ok(which) = std::env::var(CHILD) else {
        return;
    };
    let group = test_name("criterion_child");
    if which == "real" {
        let mut c = criterion::Criterion::default().configure_from_args();
        real_definitions(&mut c, &group);
        c.final_summary();
    } else {
        let mut c = mine::Criterion::default().configure_from_args();
        shim_definitions(&mut c, &group);
        c.final_summary();
    }
}

/// What a child that runs the benchmarks under `which` prints between the harness's lines, with
/// `args` after the filter that names it.
fn child(which: &str, args: &[&str]) -> Vec<String> {
    let name = test_name("criterion_child");
    let home = tempfile::tempdir().expect("a folder for criterion's files");
    let output = Command::new(std::env::current_exe().expect("this test binary"))
        .arg(&name)
        .arg("--nocapture")
        .args(args)
        .env(CHILD, which)
        .env("CRITERION_HOME", home.path())
        .output()
        .expect("the child runs");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{which} {args:?}: {output:?}");
    // The harness names the test before its output or with its result: without the name, its
    // result is a line of its own, `ok`, either way.
    let printed = printed.replace(&format!("test {name} ... "), "");
    printed
        .lines()
        .skip_while(|line| *line != "running 1 test")
        .skip(1)
        .take_while(|line| *line != "ok")
        .map(str::to_owned)
        .collect()
}

#[test]
fn both_run_each_routine_once_as_cargo_test_benches_asks() {
    let real = child("real", &[]);
    let shim = child("shim", &[]);
    assert_eq!(shim, real);

    // Each benchmark of the first group, once, and a line after the group.
    let group = test_name("criterion_child");
    let tested: Vec<&String> = real
        .iter()
        .filter(|line| line.starts_with("Testing "))
        .collect();
    let names = [
        "iter",
        "custom",
        "custom_owned",
        "batched/per_iteration",
        "batched/small",
        "batched/large",
        "batched/batches",
        "batched/iterations",
    ];
    let wanted: Vec<String> = names
        .iter()
        .map(|name| format!("Testing {group}/{name}"))
        .collect();
    assert_eq!(tested, wanted.iter().collect::<Vec<_>>());
    for line in [
        "LOG iter routine",
        "LOG custom routine of 1",
        "LOG custom_owned routine of 1",
        "LOG small setup",
        "LOG iterations routine of 7",
    ] {
        assert_eq!(
            real.iter().filter(|seen| *seen == line).count(),
            1,
            "{line}"
        );
    }
    assert!(
        !real.iter().any(|line| line.contains("left_out")),
        "{real:?}"
    );
    assert_eq!(
        real.iter().filter(|line| *line == "Success").count(),
        names.len()
    );
    assert_eq!(real.last().map(String::as_str), Some(""), "{real:?}");
}

#[test]
fn both_take_the_flags_cargo_passes_alike() {
    for args in [
        &["--test"][..],
        &["--exact"],
        &["--include-ignored", "--test"],
        &["--show-output"],
    ] {
        let real = child("real", args);
        let shim = child("shim", args);
        assert_eq!(shim, real, "{args:?}");
    }

    // An exact filter names no benchmark here: the harness's name is not an id.
    assert_eq!(child("shim", &["--exact"]), Vec::<String>::new());
}

/// The iteration counts each call of the bench function was given, under the shim set by
/// `args`, for a group that samples as `mode` says.
fn sampled(args: &[&str], mode: mine::SamplingMode) -> Vec<u64> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut c = mine::Criterion::default().configure_from(args.iter().map(|arg| (*arg).to_owned()));
    let mut group = c.benchmark_group("sampled");
    group
        .sample_size(10)
        .warm_up_time(Duration::from_millis(20))
        .measurement_time(Duration::from_millis(50))
        .sampling_mode(mode);
    let log = Rc::clone(&seen);
    group.bench_function("sleep", move |b| {
        b.iter_custom(|iters| {
            log.borrow_mut().push(iters);
            // 10 microseconds an iteration, as measured, and at least as long on the clock: the
            // warm-up ends by the clock.
            let took = Duration::from_micros(10 * iters);
            std::thread::sleep(took);
            took
        });
    });
    group.finish();
    seen.take()
}

#[test]
fn the_shim_measures_with_bench_alone() {
    // --bench alone measures: a warm-up of doubling counts, then ten samples.
    let linear = sampled(&["--bench"], mine::SamplingMode::Linear);
    assert!(linear.len() > 10, "{linear:?}");
    let (warm, samples) = linear.split_at(linear.len() - 10);
    assert_eq!(warm[0], 1);
    assert!(
        warm.windows(2).all(|pair| pair[1] == pair[0] * 2),
        "{warm:?}"
    );
    let step = samples[0];
    assert!(step >= 1);
    assert_eq!(samples, (1..=10).map(|i| step * i).collect::<Vec<u64>>());
    // 50 ms over 55 steps of 10 µs: about 91 iterations a step.
    assert!((80..=100).contains(&step), "{samples:?}");

    let flat = sampled(&["--bench"], mine::SamplingMode::Flat);
    let samples = &flat[flat.len() - 10..];
    assert!(
        samples
            .iter()
            .all(|&iters| iters == samples[0] && iters >= 400),
        "{samples:?}"
    );

    // --test, alone or with --bench, and no flag at all: once.
    for args in [&["--test"][..], &["--bench", "--test"], &[]] {
        assert_eq!(sampled(args, mine::SamplingMode::Auto), [1], "{args:?}");
    }

    // --list and --ignored run nothing.
    for args in [
        &["--list"][..],
        &["--list", "--format", "terse"],
        &["--ignored"],
    ] {
        assert!(
            sampled(args, mine::SamplingMode::Auto).is_empty(),
            "{args:?}"
        );
    }
}

#[test]
fn the_shim_filters_by_text_at_either_end_or_exactly() {
    for (args, runs) in [
        (&["sampled"][..], true),
        (&["sleep"], true),
        (&["sampled/sleep"], true),
        (&["^sampled"], true),
        (&["^sleep"], false),
        (&["sleep$"], true),
        (&["^sampled/sleep$"], true),
        (&["^sampled/slee$"], false),
        (&["other"], false),
        (&["sampled/sleep", "--exact"], true),
        (&["sampled", "--exact"], false),
        (&["--ignored", "sampled"], false),
        (&["--", "sampled"], true),
    ] {
        let ran = sampled(args, mine::SamplingMode::Auto);
        assert_eq!(!ran.is_empty(), runs, "{args:?}");
    }
}

#[test]
#[should_panic(expected = "Benchmark IDs must be unique within a group")]
fn the_shim_refuses_an_id_twice() {
    let mut c = mine::Criterion::default().configure_from(["--list".to_owned()]);
    let mut group = c.benchmark_group("twice");
    group.bench_function("same", |b| b.iter(|| ()));
    group.bench_function("same", |b| b.iter(|| ()));
}

#[test]
#[should_panic(expected = "Benchmark function must call Bencher::iter or related method.")]
fn the_shim_refuses_a_function_that_does_not_iterate() {
    let mut c = mine::Criterion::default().configure_from(["--test".to_owned()]);
    c.benchmark_group("idle").bench_function("idle", |_| ());
}

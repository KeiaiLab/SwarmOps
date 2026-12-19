//! The rayon shim of the Rattle build (`rattle/shims/rayon`) against the `rayon` crate it stands
//! in for there. Every test of the `suite` macro is written once and runs twice, on the shim
//! (`shim::`) and on the crate (`real::`): the chains SwarmOps writes give the same results in
//! the same order, fail and panic alike, run on as many threads, and a pool's size reads the
//! same inside and outside `install`. What `RAYON_NUM_THREADS` does to the global pool is
//! compared in child processes, since a test cannot set a variable of its own process.

#[path = "../../../rattle/shims/rayon/src/lib.rs"]
mod mine;

use std::any::Any;
use std::collections::HashSet;
use std::hint::black_box;
use std::panic::{catch_unwind, panic_any};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use swarmops_process::Command;

/// The input lengths every chain is tried on.
const SIZES: [usize; 6] = [0, 1, 2, 7, 1000, 100_000];

/// The sizes of the pools every chain is tried in, beside the global pool.
const POOLS: [usize; 3] = [1, 2, 8];

const NUM_THREADS: &str = "RAYON_NUM_THREADS";

/// Set in the child processes that print the global pool's size.
const CHILD: &str = "SHIM_RAYON_CHILD";

/// The error of the item at a place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Failure(usize);

/// The size the global pool has in this process, by the rule rayon documents.
fn global_size() -> usize {
    let value = std::env::var(NUM_THREADS).ok();
    mine::threads_from_env(value.as_deref()).unwrap_or_else(cores)
}

fn cores() -> usize {
    thread::available_parallelism().map_or(1, usize::from)
}

/// What a caught panic said.
fn message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_owned();
    }
    payload
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default()
}

/// How many items are running at once, and the threads that ran any.
#[derive(Default)]
struct InFlight {
    state: Mutex<Flight>,
    changed: Condvar,
}

#[derive(Default)]
struct Flight {
    now: usize,
    most: usize,
    threads: HashSet<ThreadId>,
}

impl InFlight {
    fn lock(&self) -> std::sync::MutexGuard<'_, Flight> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enter(&self) {
        let mut flight = self.lock();
        flight.now += 1;
        flight.most = flight.most.max(flight.now);
        flight.threads.insert(thread::current().id());
        self.changed.notify_all();
    }

    fn leave(&self) {
        self.lock().now -= 1;
    }

    /// Enters, then waits until `want` items have been running at once, for at most five
    /// seconds; whether they have.
    fn meet(&self, want: usize) -> bool {
        self.enter();
        let (flight, _) = self
            .changed
            .wait_timeout_while(self.lock(), Duration::from_secs(5), |f| f.most < want)
            .unwrap_or_else(PoisonError::into_inner);
        flight.most >= want
    }

    fn most(&self) -> usize {
        self.lock().most
    }

    fn threads(&self) -> usize {
        self.lock().threads.len()
    }
}

/// About a microsecond of work on `seed`.
fn spin(seed: u64) -> u64 {
    let mut x = seed;
    for _ in 0..690 {
        x = black_box(x)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
    }
    x
}

/// The shortest of five runs of `run`.
fn best(run: impl Fn()) -> Duration {
    (0..5)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed()
        })
        .min()
        .unwrap_or_default()
}

macro_rules! suite {
    ($name:ident, $($lib:tt)+) => {
        mod $name {
            use super::*;
            use $($lib)+ as par;
            use par::prelude::*;

            fn pool(threads: usize) -> par::ThreadPool {
                par::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .expect("a pool")
            }

            /// Runs `body` on the global pool, then in a pool of each size.
            fn everywhere(body: impl Fn() + Send + Sync) {
                body();
                for threads in POOLS {
                    pool(threads).install(&body);
                }
            }

            /// The collection's own constructor, as a generic caller names it.
            fn gather<C: FromParallelIterator<usize>>(input: &[usize]) -> C {
                C::from_par_iter(input.par_iter().map(|&n| n + 1))
            }

            fn numbers(len: usize) -> Vec<usize> {
                (0..len).collect()
            }

            /// The store's `put_all`: a generic indexed iterator, mapped by a fallible closure
            /// that borrows, collected in the pool given or the current one.
            fn put_all(
                pool: Option<&par::ThreadPool>,
                seen: &AtomicUsize,
                items: impl IndexedParallelIterator<Item = String>,
            ) -> Result<Vec<usize>, Failure> {
                let put = |item: String| {
                    seen.fetch_add(1, Ordering::Relaxed);
                    match item.strip_prefix("bad ") {
                        Some(at) => Err(Failure(at.parse().expect("a place"))),
                        None => Ok(item.len()),
                    }
                };
                let put_all = || items.map(put).collect();
                match pool {
                    Some(pool) => pool.install(put_all),
                    None => put_all(),
                }
            }

            /// The store's `fsync_dirs`: every item's result, whatever the others return.
            fn sync_all(
                pool: Option<&par::ThreadPool>,
                seen: &AtomicUsize,
                dirs: &[usize],
            ) -> Vec<Result<(), Failure>> {
                let sync = |dir: &usize| {
                    seen.fetch_add(1, Ordering::Relaxed);
                    if dir % 3 == 0 { Err(Failure(*dir)) } else { Ok(()) }
                };
                let threads =
                    pool.map_or_else(par::current_num_threads, par::ThreadPool::current_num_threads);
                if threads <= 1 || dirs.len() <= 1 {
                    return dirs.iter().map(sync).collect();
                }
                let sync_all = || dirs.par_iter().map(sync).collect();
                match pool {
                    Some(pool) => pool.install(sync_all),
                    None => sync_all(),
                }
            }

            #[test]
            fn a_slice_maps_into_a_vec_in_order() {
                everywhere(|| {
                    for len in SIZES {
                        let input = numbers(len);
                        let got: Vec<usize> = input.par_iter().map(|&n| n * 3 + 1).collect();
                        let want: Vec<usize> = input.iter().map(|&n| n * 3 + 1).collect();
                        assert_eq!(got, want, "{len} items");
                        let gathered: Vec<usize> = gather(&input);
                        assert_eq!(gathered, (1..=len).collect::<Vec<_>>());

                        let texts: Vec<String> =
                            input[..].par_iter().map(ToString::to_string).collect();
                        assert_eq!(texts.len(), len);
                        assert!(texts.iter().enumerate().all(|(at, text)| *text == at.to_string()));
                    }
                });
            }

            /// A slice held by reference, as the workspaces' scan and writes hold theirs: `par_iter`
            /// on the reference walks the slice.
            #[test]
            fn a_borrowed_slice_is_walked_as_the_slice_is() {
                everywhere(|| {
                    for len in SIZES {
                        let input = numbers(len);
                        let borrowed: &[usize] = &input;
                        let got: Vec<usize> = borrowed.par_iter().map(|&n| n + 2).collect();
                        assert_eq!(got, (2..len + 2).collect::<Vec<_>>(), "{len} items");

                        let seen = AtomicUsize::new(0);
                        let each: Result<(), Failure> = borrowed.par_iter().try_for_each(|_| {
                            seen.fetch_add(1, Ordering::Relaxed);
                            Ok(())
                        });
                        assert_eq!(each, Ok(()));
                        assert_eq!(seen.into_inner(), len);
                    }
                });
            }

            #[test]
            fn a_slice_maps_into_a_result_of_a_vec() {
                everywhere(|| {
                    for len in SIZES {
                        let input: Vec<(String, usize)> =
                            numbers(len).into_iter().map(|n| (n.to_string(), n)).collect();
                        let got: Result<Vec<Option<usize>>, Failure> = (input.par_iter())
                            .map(|(text, n)| match text.parse::<usize>() {
                                Ok(parsed) if parsed == *n => Ok((n % 2 == 0).then_some(*n)),
                                _ => Err(Failure(*n)),
                            })
                            .collect();
                        let want: Vec<Option<usize>> =
                            (0..len).map(|n| (n % 2 == 0).then_some(n)).collect();
                        assert_eq!(got, Ok(want), "{len} items");
                    }
                });
            }

            #[test]
            fn a_result_collected_inside_install_takes_its_type_from_the_caller() {
                fn looks(threads: usize, apart: &[usize]) -> Result<Vec<String>, Failure> {
                    let pool = (par::ThreadPoolBuilder::new())
                        .num_threads(threads)
                        .build()
                        .map_err(|e| {
                            eprintln!("the {threads} threads did not start: {e}");
                            Failure(usize::MAX)
                        })?;
                    let prefix = String::from("row ");
                    pool.install(|| {
                        (apart.par_iter())
                            .map(|&at| Ok(format!("{prefix}{at}")))
                            .collect::<Result<_, _>>()
                    })
                }
                for threads in POOLS {
                    for len in SIZES {
                        let rows = looks(threads, &numbers(len)).expect("no row fails");
                        assert_eq!(rows.len(), len);
                        assert!(rows.iter().enumerate().all(|(at, row)| *row == format!("row {at}")));
                    }
                }
            }

            #[test]
            fn a_vec_gives_its_items_away_in_order() {
                everywhere(|| {
                    for len in SIZES {
                        let owned: Vec<String> = numbers(len).iter().map(ToString::to_string).collect();
                        let want = owned.clone();
                        let got: Vec<String> = owned.into_par_iter().map(|text| text).collect();
                        assert_eq!(got, want, "{len} items");

                        // The external id index's shape: borrowed pairs, a named closure.
                        let paths: Vec<String> = numbers(len).iter().map(|n| format!("p{n}")).collect();
                        let entries: Vec<(Vec<u8>, usize)> =
                            numbers(len).into_iter().map(|n| (vec![0; n % 5], n)).collect();
                        let place = |(path, (key, n)): (&String, &(Vec<u8>, usize))| {
                            if *path == format!("p{n}") { Ok(key.len()) } else { Err(Failure(*n)) }
                        };
                        let work: Vec<_> = paths.iter().zip(&entries).collect();
                        let place_all = || work.into_par_iter().map(place).collect::<Result<_, _>>();
                        let placed: Vec<usize> = place_all().expect("every path is its entry's");
                        let want: Vec<usize> = (0..len).map(|n| n % 5).collect();
                        assert_eq!(placed, want, "{len} items");
                    }
                });
            }

            #[test]
            fn a_generic_indexed_iterator_is_put_on_either_pool() {
                let own = pool(4);
                for pool in [None, Some(&own)] {
                    for len in SIZES {
                        let seen = AtomicUsize::new(0);
                        let items: Vec<String> = numbers(len).iter().map(|n| "x".repeat(n % 9)).collect();
                        let want: Vec<usize> = (0..len).map(|n| n % 9).collect();
                        assert_eq!(put_all(pool, &seen, items.into_par_iter()), Ok(want.clone()));
                        assert_eq!(seen.swap(0, Ordering::Relaxed), len);

                        // As `put_batch` does: a mapped iterator is an indexed one too.
                        let pairs: Vec<(usize, Vec<u8>)> =
                            numbers(len).into_iter().map(|n| (n, vec![b'x'; n % 9])).collect();
                        let items = (pairs.into_par_iter())
                            .map(|(_, bytes)| String::from_utf8(bytes).expect("ASCII"));
                        assert_eq!(put_all(pool, &seen, items), Ok(want));
                        assert_eq!(seen.load(Ordering::Relaxed), len);

                        if len > 0 {
                            let bad = len / 2;
                            let items: Vec<String> = numbers(len)
                                .iter()
                                .map(|&n| if n == bad { format!("bad {n}") } else { String::new() })
                                .collect();
                            assert_eq!(put_all(pool, &seen, items.into_par_iter()), Err(Failure(bad)));
                        }
                    }
                }
            }

            #[test]
            fn results_collected_into_a_vec_are_all_made() {
                let pools = [pool(1), pool(2), pool(8)];
                for pool in [None, Some(&pools[0]), Some(&pools[1]), Some(&pools[2])] {
                    for len in SIZES {
                        let seen = AtomicUsize::new(0);
                        let dirs = numbers(len);
                        let got = sync_all(pool, &seen, &dirs);
                        let want: Vec<Result<(), Failure>> = (0..len)
                            .map(|n| if n % 3 == 0 { Err(Failure(n)) } else { Ok(()) })
                            .collect();
                        assert_eq!(got, want, "{len} items");
                        assert_eq!(seen.load(Ordering::Relaxed), len, "each once");
                    }
                }
            }

            #[test]
            fn try_for_each_runs_every_item_once() {
                everywhere(|| {
                    for len in SIZES {
                        let input = numbers(len);
                        let (count, sum) = (AtomicUsize::new(0), AtomicUsize::new(0));
                        let done: Result<(), Failure> = input.par_iter().try_for_each(|&n| {
                            count.fetch_add(1, Ordering::Relaxed);
                            sum.fetch_add(n, Ordering::Relaxed);
                            Ok(())
                        });
                        assert_eq!(done, Ok(()));
                        assert_eq!(count.load(Ordering::Relaxed), len);
                        assert_eq!(sum.load(Ordering::Relaxed), input.iter().sum::<usize>());
                    }
                });
            }

            #[test]
            fn one_failing_item_fails_the_call_with_its_error() {
                everywhere(|| {
                    for len in [1, 2, 7, 1000, 100_000] {
                        let input = numbers(len);
                        for bad in [0, len / 2, len - 1] {
                            let fail = |n: usize| if n == bad { Err(Failure(n)) } else { Ok(n) };
                            let collected: Result<Vec<usize>, Failure> =
                                input.par_iter().map(|&n| fail(n)).collect();
                            assert_eq!(collected, Err(Failure(bad)), "{len} items");
                            let owned: Result<Vec<usize>, Failure> =
                                input.clone().into_par_iter().map(fail).collect();
                            assert_eq!(owned, Err(Failure(bad)), "{len} items");
                            let each = input.par_iter().try_for_each(|&n| fail(n).map(|_| ()));
                            assert_eq!(each, Err(Failure(bad)), "{len} items");
                        }
                    }
                });
            }

            #[test]
            fn of_several_failing_items_one_error_comes_back() {
                everywhere(|| {
                    for len in [2, 7, 1000, 100_000] {
                        let input = numbers(len);
                        let fail = |n: usize| if n % 3 == 1 { Err(Failure(n)) } else { Ok(()) };
                        let collected: Result<Vec<()>, Failure> =
                            input.par_iter().map(|&n| fail(n)).collect();
                        let Failure(at) = collected.expect_err("an item fails");
                        assert!(at < len && at % 3 == 1, "the error of item {at}");
                        let Failure(at) = (input.par_iter())
                            .try_for_each(|&n| fail(n))
                            .expect_err("an item fails");
                        assert!(at < len && at % 3 == 1, "the error of item {at}");
                    }
                });
            }

            #[test]
            fn a_failure_stops_the_items_not_started() {
                let len = 2000;
                let input = numbers(len);
                let pool = pool(4);
                let slow = |ran: &AtomicUsize, n: usize| {
                    if n == 0 {
                        return Err(Failure(0));
                    }
                    thread::sleep(Duration::from_millis(1));
                    ran.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                };

                let ran = AtomicUsize::new(0);
                let each = pool.install(|| input.par_iter().try_for_each(|&n| slow(&ran, n)));
                assert_eq!(each, Err(Failure(0)));
                let after = ran.load(Ordering::Relaxed);
                assert!(after < len / 10, "{after} items ran after the failure");

                let ran = AtomicUsize::new(0);
                let collected: Result<Vec<()>, Failure> =
                    pool.install(|| input.par_iter().map(|&n| slow(&ran, n)).collect());
                assert_eq!(collected, Err(Failure(0)));
                let after = ran.load(Ordering::Relaxed);
                assert!(after < len / 10, "{after} items ran after the failure");
            }

            #[test]
            fn a_pool_runs_as_many_items_at_once_as_it_has_threads() {
                for threads in [2, 8] {
                    let flight = InFlight::default();
                    let met: Vec<bool> = pool(threads).install(|| {
                        (numbers(threads).par_iter())
                            .map(|_| {
                                let met = flight.meet(threads);
                                flight.leave();
                                met
                            })
                            .collect()
                    });
                    assert_eq!(met, vec![true; threads], "{threads} at once");
                    assert_eq!(flight.threads(), threads);
                }
            }

            #[test]
            fn the_global_pool_runs_items_at_once() {
                let threads = par::current_num_threads().min(4);
                if threads < 2 {
                    return;
                }
                let flight = InFlight::default();
                let met: Vec<bool> = (numbers(threads).into_par_iter())
                    .map(|_| {
                        let met = flight.meet(threads);
                        flight.leave();
                        met
                    })
                    .collect();
                assert_eq!(met, vec![true; threads]);
            }

            #[test]
            fn a_pool_never_runs_more_items_at_once_than_it_has_threads() {
                for threads in [1, 2, 3] {
                    let flight = InFlight::default();
                    pool(threads).install(|| {
                        (numbers(96).par_iter())
                            .try_for_each(|_| {
                                flight.enter();
                                thread::sleep(Duration::from_millis(1));
                                flight.leave();
                                Ok::<(), Failure>(())
                            })
                            .expect("no item fails");
                    });
                    assert_eq!(flight.most(), threads);
                    assert_eq!(flight.threads(), threads);
                }
            }

            #[test]
            fn the_current_size_is_the_installed_pools() {
                let global = par::current_num_threads();
                assert_eq!(global, global_size());

                for threads in POOLS {
                    let pool = pool(threads);
                    assert_eq!(pool.current_num_threads(), threads);
                    assert_eq!(par::current_num_threads(), global, "building changes nothing");
                    assert_eq!(pool.install(par::current_num_threads), threads);
                    assert_eq!(par::current_num_threads(), global, "back outside");

                    // The pool's workers report its size too.
                    let inside: Vec<usize> = pool.install(|| {
                        (numbers(64).par_iter()).map(|_| par::current_num_threads()).collect()
                    });
                    assert_eq!(inside, vec![threads; 64]);
                }

                // A size of 0 is the global pool's.
                let unsized_pool = par::ThreadPoolBuilder::default().build().expect("a pool");
                assert_eq!(unsized_pool.current_num_threads(), global);
                assert_eq!(pool(0).install(par::current_num_threads), global);

                // What install returns is the closure's value, borrowed data among it.
                let text = String::from("held");
                let held: &str = pool(2).install(|| text.as_str());
                assert_eq!(held, "held");
            }

            #[test]
            fn installs_nest_and_unwind() {
                let global = par::current_num_threads();
                let (two, three) = (pool(2), pool(3));
                let sizes = two.install(|| {
                    let before = par::current_num_threads();
                    let inner = three.install(par::current_num_threads);
                    let again = two.install(par::current_num_threads);
                    (before, inner, again, par::current_num_threads())
                });
                assert_eq!(sizes, (2, 3, 2, 2));
                assert_eq!(par::current_num_threads(), global);

                // From inside a worker of one pool, another pool is installed.
                let inside: Vec<usize> = two.install(|| {
                    (numbers(4).par_iter())
                        .map(|_| three.install(par::current_num_threads))
                        .collect()
                });
                assert_eq!(inside, vec![3; 4]);

                // A panic inside install passes through it and leaves the size as it was.
                let caught = catch_unwind(|| pool(2).install(|| panic_any("inside install")));
                let payload = caught.expect_err("the panic passes install");
                assert_eq!(message(payload.as_ref()), "inside install");
                assert_eq!(par::current_num_threads(), global);
                let caught = catch_unwind(|| {
                    pool(3).install(|| pool(2).install(|| panic_any("two deep")));
                });
                assert_eq!(message(caught.expect_err("it passes both").as_ref()), "two deep");
                assert_eq!(par::current_num_threads(), global);
            }

            #[test]
            fn a_panic_in_an_item_reaches_the_caller() {
                everywhere(|| {
                    let size = par::current_num_threads();
                    let caught = catch_unwind(|| {
                        let _: Vec<usize> = (numbers(1000).par_iter())
                            .map(|&n| {
                                assert!(n != 500, "item 500");
                                n
                            })
                            .collect();
                    });
                    let payload = caught.expect_err("the panic reaches the caller");
                    assert_eq!(message(payload.as_ref()), "item 500");

                    let caught = catch_unwind(|| {
                        (numbers(1000).into_par_iter()).try_for_each(|n| {
                            assert!(n != 7, "item 7");
                            Ok::<(), Failure>(())
                        })
                    });
                    let payload = caught.expect_err("the panic reaches the caller");
                    assert_eq!(message(payload.as_ref()), "item 7");

                    // The thread is as it was: the same size, and the next call works.
                    assert_eq!(par::current_num_threads(), size);
                    let sum: Vec<usize> = numbers(100).par_iter().map(|&n| n + 1).collect();
                    assert_eq!(sum.iter().sum::<usize>(), 5050);
                });
            }

            #[test]
            fn a_parallel_call_inside_another_ends_and_adds_no_threads() {
                let nested = |threads: &Mutex<HashSet<ThreadId>>| -> Vec<usize> {
                    (numbers(8).par_iter())
                        .map(|&outer| {
                            let inner: Vec<usize> = (numbers(50).par_iter())
                                .map(|&n| {
                                    let mut threads =
                                        threads.lock().unwrap_or_else(PoisonError::into_inner);
                                    threads.insert(thread::current().id());
                                    outer * n
                                })
                                .collect();
                            assert_eq!(inner, (0..50).map(|n| outer * n).collect::<Vec<_>>());
                            inner.iter().sum()
                        })
                        .collect()
                };
                let want: Vec<usize> = (0..8).map(|outer| outer * 1225).collect();

                let threads = Mutex::new(HashSet::new());
                assert_eq!(pool(4).install(|| nested(&threads)), want);
                let used = threads.into_inner().unwrap_or_else(PoisonError::into_inner);
                assert!(used.len() <= 4, "{} threads in a pool of 4", used.len());

                let threads = Mutex::new(HashSet::new());
                assert_eq!(nested(&threads), want);
                let used = threads.into_inner().unwrap_or_else(PoisonError::into_inner);
                assert!(used.len() <= par::current_num_threads());

                // Three deep, with a fallible call innermost.
                let deep: Vec<Vec<Result<(), Failure>>> = pool(3).install(|| {
                    (numbers(6).par_iter())
                        .map(|&a| {
                            (numbers(6).into_par_iter())
                                .map(|b| numbers(6).par_iter().try_for_each(|&c| {
                                    if a == 5 && b == 5 && c == 5 { Err(Failure(c)) } else { Ok(()) }
                                }))
                                .collect()
                        })
                        .collect()
                });
                let failed = deep.iter().flatten().filter(|done| done.is_err()).count();
                assert_eq!((deep.len(), failed), (6, 1));
                assert_eq!(deep[5][5], Err(Failure(5)));
            }

            #[test]
            fn many_small_calls_from_several_threads_at_once() {
                let three = pool(3);
                thread::scope(|scope| {
                    for caller in 0..6_usize {
                        let three = &three;
                        scope.spawn(move || {
                            for round in 0..150_usize {
                                let input: Vec<usize> = (0..16).map(|n| caller + round * n).collect();
                                let call = || -> Result<Vec<usize>, Failure> {
                                    input.par_iter().map(|&n| Ok(n * 2)).collect()
                                };
                                let got = if round % 2 == 0 { call() } else { three.install(call) };
                                let want: Vec<usize> = input.iter().map(|&n| n * 2).collect();
                                assert_eq!(got, Ok(want));
                            }
                        });
                    }
                });
            }

            #[test]
            fn a_build_error_is_an_error() {
                fn error<E: std::error::Error + Send + Sync + 'static>() {}
                error::<par::ThreadPoolBuildError>();
                let built: Result<par::ThreadPool, String> = par::ThreadPoolBuilder::default()
                    .num_threads(2)
                    .build()
                    .map_err(|e| format!("the threads did not start: {e} ({e:?})"));
                let pool = built.expect("two threads start");
                assert_eq!(pool.current_num_threads(), 2);
                assert!(format!("{pool:?}").contains("ThreadPool"));
            }

            /// Not a check: what 100,000 items of about a microsecond cost collected, and what
            /// 2,000 calls of 16 such items cost, on the global pool.
            #[test]
            #[ignore = "a measurement: cargo test --release -- --ignored --nocapture measure"]
            fn measure() {
                let name = stringify!($name);
                let threads = par::current_num_threads();
                let input: Vec<u64> = (0..100_000).collect();
                let alone = best(|| {
                    black_box(input.iter().map(|&n| spin(n)).collect::<Vec<u64>>());
                });
                let collected = best(|| {
                    black_box(input.par_iter().map(|&n| spin(n)).collect::<Vec<u64>>());
                });
                let small = &input[..16];
                let alone_small = best(|| {
                    for _ in 0..2000 {
                        black_box(small.iter().map(|&n| spin(n)).collect::<Vec<u64>>());
                    }
                });
                let calls = best(|| {
                    for _ in 0..2000 {
                        black_box(small.par_iter().map(|&n| spin(n)).collect::<Vec<u64>>());
                    }
                });
                println!(
                    "MEASURE {name}: {threads} threads; 100000 items collected in {collected:?} \
                     (one thread, no pool: {alone:?}); 2000 calls of 16 items in {calls:?}, {:?} \
                     a call (one thread, no pool: {alone_small:?})",
                    calls / 2000,
                );
            }
        }
    };
}

suite!(shim, super::mine);
suite!(real, ::rayon);

#[test]
fn the_variable_is_read_as_rayon_reads_it() {
    let cases = [
        (None, None),
        (Some("1"), Some(1)),
        (Some("4"), Some(4)),
        (Some("007"), Some(7)),
        (Some("+4"), Some(4)),
        (Some("0"), None),
        (Some(""), None),
        (Some("-1"), None),
        (Some(" 4"), None),
        (Some("4 "), None),
        (Some("4.0"), None),
        (Some("four"), None),
        (Some("99999999999999999999999999"), None),
    ];
    for (value, want) in cases {
        assert_eq!(mine::threads_from_env(value), want, "{value:?}");
    }
}

/// The shim's own promise, which rayon does not make: of several failing items the error is the
/// first one's in input order, and every item before it has run.
#[test]
fn the_shim_returns_the_first_error_in_input_order() {
    use mine::prelude::*;
    let pool = mine::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()
        .expect("a pool");
    let input: Vec<usize> = (0..20_000).collect();
    for first in [0, 1, 777, 9_999, 19_999] {
        let ran = Mutex::new(HashSet::new());
        let item = |n: usize| {
            ran.lock().unwrap_or_else(PoisonError::into_inner).insert(n);
            if n >= first && (n - first).is_multiple_of(5) {
                Err(Failure(n))
            } else {
                Ok(())
            }
        };
        let collected: Result<Vec<()>, Failure> =
            pool.install(|| input.par_iter().map(|&n| item(n)).collect());
        assert_eq!(collected, Err(Failure(first)));
        let each = pool.install(|| input.clone().into_par_iter().try_for_each(item));
        assert_eq!(each, Err(Failure(first)));
        let ran = ran.into_inner().unwrap_or_else(PoisonError::into_inner);
        assert!(
            (0..=first).all(|n| ran.contains(&n)),
            "all up to {first} ran"
        );
    }
}

/// The shim's own impl, which rayon does not have: a reference to a borrowed slice is a parallel
/// iterator over the slice's items, in their order. It is what `par_iter` on a `&[T]` resolves
/// to under Rattle, where a slice cannot be the type a trait is implemented for.
#[test]
fn the_shim_walks_a_reference_to_a_borrowed_slice() {
    use mine::prelude::*;
    for len in SIZES {
        let input: Vec<usize> = (0..len).collect();
        let borrowed: &[usize] = &input;
        let by_reference: &&[usize] = &borrowed;
        let got: Vec<usize> = by_reference.into_par_iter().map(|&n| n * 2).collect();
        let want: Vec<usize> = input.iter().map(|&n| n * 2).collect();
        assert_eq!(got, want, "{len} items");
    }
}

/// The shim's own way, where rayon moves the closure to a worker: `install` runs it on the
/// calling thread, a pool of one thread runs every item there, and the caller is one of a
/// larger pool's workers.
#[test]
fn the_shim_works_on_the_calling_thread() {
    use mine::prelude::*;
    let me = thread::current().id();
    let pool = |threads| {
        mine::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("a pool")
    };
    assert_eq!(pool(4).install(|| thread::current().id()), me);
    let ids: Vec<ThreadId> =
        pool(1).install(|| [0; 50].par_iter().map(|_| thread::current().id()).collect());
    assert_eq!(ids, vec![me; 50]);
    let flight = InFlight::default();
    let met: Vec<(bool, ThreadId)> = pool(4).install(|| {
        ([0; 4].par_iter())
            .map(|_| {
                let met = flight.meet(4);
                flight.leave();
                (met, thread::current().id())
            })
            .collect()
    });
    assert!(met.iter().all(|&(met, _)| met));
    assert_eq!(met.iter().filter(|&&(_, id)| id == me).count(), 1);
}

/// Prints the global pool's size by the shim and by the crate, in a child process alone.
#[test]
fn global_size_child() {
    if std::env::var_os(CHILD).is_some() {
        let (shim, real) = (mine::current_num_threads(), rayon::current_num_threads());
        println!("\nSIZES {shim} {real}");
    }
}

/// The sizes a child process prints with `RAYON_NUM_THREADS` set to `value`, or unset.
fn child_sizes(value: Option<&str>) -> (usize, usize) {
    // The child test's whole name, whatever module of whatever test binary this file is.
    let name = format!(
        "{}::global_size_child",
        module_path!().split_once("::").map_or("", |(_, rest)| rest)
    );
    let name = name.trim_start_matches("::");
    let mut child = Command::new(std::env::current_exe().expect("the test's own path"));
    child
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env_remove("RAYON_RS_NUM_CPUS");
    match value {
        Some(value) => child.env(NUM_THREADS, value),
        None => child.env_remove(NUM_THREADS),
    };
    let output = child.output().expect("the child runs");
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8_lossy(&output.stdout);
    let line = printed
        .lines()
        .find_map(|line| line.strip_prefix("SIZES "))
        .expect("the child printed its sizes");
    let (shim, real) = line.split_once(' ').expect("two sizes");
    (shim.parse().expect("a size"), real.parse().expect("a size"))
}

#[test]
fn the_variable_sizes_the_global_pool_of_both() {
    for value in [
        None,
        Some("1"),
        Some("3"),
        Some("+2"),
        Some("011"),
        Some("0"),
        Some(""),
        Some("-1"),
        Some(" 4"),
        Some("4 "),
        Some("2.0"),
        Some("two"),
    ] {
        let want = mine::threads_from_env(value).unwrap_or_else(cores);
        assert_eq!(child_sizes(value), (want, want), "{value:?}");
    }
}

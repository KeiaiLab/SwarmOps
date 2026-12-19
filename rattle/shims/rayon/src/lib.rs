//! Data parallelism: the part of the `rayon` crate's interface that SwarmOps calls. That is a
//! parallel iterator over a slice (`par_iter`) or a `Vec` (`into_par_iter`), `map` over it, then
//! `collect` into a `Vec` or a `Result` of one, or `try_for_each`; and a pool of a chosen size
//! ([`ThreadPoolBuilder`], [`ThreadPool::install`]) beside the global one, which
//! `RAYON_NUM_THREADS` sizes.
//!
//! How it differs from rayon:
//!
//! - There are no standing worker threads and no work stealing. A pool is only a size. Each
//!   parallel call starts its own scoped threads, one fewer than the smaller of the current
//!   size and the item count, and the calling thread works beside them. A call therefore pays
//!   for its thread starts, where rayon's pool is already running.
//! - `install` runs its closure on the calling thread, where rayon moves it to a worker.
//! - A parallel call made from inside a worker of another parallel call runs on that worker
//!   alone, one item after another: nesting cannot deadlock and adds no threads. `install` on
//!   a different pool from inside a worker is the exception: calls under it start that pool's
//!   threads, as rayon would run them on that pool.
//! - With a size of one, or a single item, the call runs on the calling thread.
//! - Of several failing items, `collect` into a `Result` and `try_for_each` return the error of
//!   the first in input order, and every item before it has run. rayon returns any one of them.
//! - `try_for_each` takes a closure that returns a `Result` alone, not an `Option`.
//! - `RAYON_NUM_THREADS` is read once, for the global pool and for every pool built with a size
//!   of 0. The deprecated `RAYON_RS_NUM_CPUS` is not read.
//! - Building a pool of more than one thread starts one thread and waits for it, to learn
//!   whether threads start at all; that is the only way `build` fails. A parallel call that
//!   cannot start a thread goes on with the threads it has.
//! - [`ParallelIterator::drive`] and [`threads_from_env`] are this shim's own.

use std::cell::Cell;
use std::fmt;
use std::io;
use std::iter::Enumerate;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;

/// The variable that sizes the global pool.
const NUM_THREADS: &str = "RAYON_NUM_THREADS";

/// The most items a worker takes from a call's queue at once.
const MAX_BATCH: usize = 1024;

/// The global pool's id; a built pool's is never 0.
const GLOBAL: u64 = 0;

/// The id of the last pool built.
static LAST_POOL: AtomicU64 = AtomicU64::new(GLOBAL);

/// The global pool's size, once read.
static GLOBAL_THREADS: OnceLock<usize> = OnceLock::new();

/// Where a thread stands: the pool its parallel calls run on, and whether it is working for
/// a parallel call now.
#[derive(Clone, Copy)]
struct Context {
    pool: u64,
    // 0 for the global pool's size, which is read when first asked for.
    threads: usize,
    worker: bool,
}

thread_local! {
    static CONTEXT: Cell<Context> = const {
        Cell::new(Context {
            pool: GLOBAL,
            threads: 0,
            worker: false,
        })
    };
}

/// Puts a thread's context back when dropped, so also when a panic passes.
struct Restore(Context);

impl Drop for Restore {
    fn drop(&mut self) {
        CONTEXT.set(self.0);
    }
}

/// Makes `context` this thread's until the value returned is dropped.
fn enter(context: Context) -> Restore {
    Restore(CONTEXT.replace(context))
}

/// The pool size that `value`, what `RAYON_NUM_THREADS` holds if it is set, asks for: a
/// positive integer as `usize::from_str` reads one. `None` for anything else, 0 among it, which
/// stands for one thread per available core. rayon has no such function: it reads the
/// variable itself.
pub fn threads_from_env(value: Option<&str>) -> Option<usize> {
    value?.parse().ok().filter(|&threads| threads > 0)
}

fn global_threads() -> usize {
    *GLOBAL_THREADS.get_or_init(|| {
        let value = std::env::var(NUM_THREADS).ok();
        threads_from_env(value.as_deref())
            .unwrap_or_else(|| thread::available_parallelism().map_or(1, usize::from))
    })
}

/// The size of the pool this thread's parallel calls run on: the pool of the innermost
/// [`ThreadPool::install`] around the caller, else the global pool.
pub fn current_num_threads() -> usize {
    match CONTEXT.get().threads {
        0 => global_threads(),
        threads => threads,
    }
}

/// A pool's threads did not start.
#[derive(Debug)]
pub struct ThreadPoolBuildError(io::Error);

impl fmt::Display for ThreadPoolBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for ThreadPoolBuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// The settings of a pool to build.
#[derive(Debug, Default)]
pub struct ThreadPoolBuilder {
    num_threads: usize,
}

impl ThreadPoolBuilder {
    /// The settings of a pool with one thread per available core, or as many as
    /// `RAYON_NUM_THREADS` says.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the pool's size; 0 is the size `new` starts with.
    #[must_use]
    pub fn num_threads(mut self, num_threads: usize) -> Self {
        self.num_threads = num_threads;
        self
    }

    /// The pool. An error if it has more than one thread and the system starts none.
    pub fn build(self) -> Result<ThreadPool, ThreadPoolBuildError> {
        let threads = match self.num_threads {
            0 => global_threads(),
            threads => threads,
        };
        if threads > 1 {
            let started = thread::Builder::new().spawn(|| ());
            // The thread does nothing, so it cannot have panicked.
            let _ = started.map_err(ThreadPoolBuildError)?.join();
        }
        Ok(ThreadPool {
            id: LAST_POOL.fetch_add(1, Ordering::Relaxed) + 1,
            threads,
        })
    }
}

/// A pool: how many threads a parallel call made under [`ThreadPool::install`] runs on.
#[derive(Debug)]
pub struct ThreadPool {
    id: u64,
    threads: usize,
}

impl ThreadPool {
    /// Runs `op` on the calling thread with this pool as the current one, and returns what it
    /// returns. The pool that was current is current again afterwards, also when `op` panics.
    pub fn install<OP, R>(&self, op: OP) -> R
    where
        OP: FnOnce() -> R + Send,
        R: Send,
    {
        // Already on this pool, perhaps as its worker: nothing changes.
        if CONTEXT.get().pool == self.id {
            return op();
        }
        let _restore = enter(Context {
            pool: self.id,
            threads: self.threads,
            worker: false,
        });
        op()
    }

    /// The pool's size.
    pub fn current_num_threads(&self) -> usize {
        self.threads
    }
}

/// Tells a call's other workers to stop when dropped by a panic.
struct StopOnPanic<'a>(&'a AtomicBool);

impl Drop for StopOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

/// What the workers of one parallel call share.
struct Shared<I> {
    /// The items not taken yet, each with its place in the input.
    queue: Mutex<Enumerate<I>>,
    /// The lowest place whose item failed; `usize::MAX` for none.
    failed: AtomicUsize,
    /// Whether a worker panicked.
    stop: AtomicBool,
    /// The items a worker takes at once.
    batch: usize,
}

impl<I: Iterator> Shared<I> {
    /// One worker's share of the call: takes items in batches until none is left, an item at
    /// a lower place has failed or a worker has panicked. Returns the worker's state.
    fn work<S>(&self, new: &impl Fn() -> S, each: &impl Fn(&mut S, usize, I::Item) -> bool) -> S {
        let _stop = StopOnPanic(&self.stop);
        let mut state = new();
        let mut taken = Vec::with_capacity(self.batch);
        // After a failure, every item still queued has a higher place than the failed one.
        while self.failed.load(Ordering::Relaxed) == usize::MAX {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            taken.extend(queue.by_ref().take(self.batch));
            drop(queue);
            if taken.is_empty() {
                break;
            }
            for (at, item) in taken.drain(..) {
                if at > self.failed.load(Ordering::Relaxed) || self.stop.load(Ordering::Relaxed) {
                    break;
                }
                if !each(&mut state, at, item) {
                    self.failed.fetch_min(at, Ordering::Relaxed);
                }
            }
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
        }
        state
    }
}

/// Runs `each` on every one of the `len` items of `items`, as [`iter::ParallelIterator::drive`]
/// says: on this thread when the current pool has one thread, there is at most one item or
/// this thread is a worker already; else on as many threads as the pool has, or as there are
/// items, this thread among them.
fn run<I, S, N, E>(items: I, len: usize, new: &N, each: &E) -> Vec<S>
where
    I: Iterator + Send,
    I::Item: Send,
    S: Send,
    N: Fn() -> S + Sync,
    E: Fn(&mut S, usize, I::Item) -> bool + Sync,
{
    let now = CONTEXT.get();
    let threads = if now.worker {
        1
    } else {
        current_num_threads().min(len)
    };
    if threads <= 1 {
        let mut state = new();
        for (at, item) in items.enumerate() {
            if !each(&mut state, at, item) {
                break;
            }
        }
        return vec![state];
    }

    let shared = Shared {
        queue: Mutex::new(items.enumerate()),
        failed: AtomicUsize::new(usize::MAX),
        stop: AtomicBool::new(false),
        batch: (len / (threads * 8)).clamp(1, MAX_BATCH),
    };
    let inside = Context {
        worker: true,
        ..now
    };
    let work = || {
        let _restore = enter(inside);
        shared.work(new, each)
    };
    thread::scope(|scope| {
        // A thread that does not start is done without: the others take its items.
        let started: Vec<_> = (1..threads)
            .filter_map(|_| thread::Builder::new().spawn_scoped(scope, work).ok())
            .collect();
        let mut states = vec![work()];
        let mut panicked = None;
        for worker in started {
            match worker.join() {
                Ok(state) => states.push(state),
                Err(payload) => panicked = panicked.or(Some(payload)),
            }
        }
        if let Some(payload) = panicked {
            pass_on(payload);
        }
        states
    })
}

/// Panics in the caller with what a worker panicked with. Where a panic aborts, as in the
/// Rattle build, no worker's panic comes back to be passed on, and the payload has no use.
#[cfg(panic = "unwind")]
fn pass_on(payload: Box<dyn std::any::Any + Send>) -> ! {
    std::panic::resume_unwind(payload)
}

/// Panics in the caller after a worker did.
#[cfg(not(panic = "unwind"))]
fn pass_on<P>(_payload: P) -> ! {
    panic!("a worker of a parallel call panicked")
}

/// The lowest failed place of a call and its error.
struct Failed<E>(Mutex<Option<(usize, E)>>);

impl<E> Failed<E> {
    fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// The value of `result`, the item at place `at`; its error is kept if no lower place
    /// has failed.
    fn keep<T>(&self, at: usize, result: Result<T, E>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                let mut lowest = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                if lowest.as_ref().is_none_or(|&(place, _)| at < place) {
                    *lowest = Some((at, error));
                }
                None
            }
        }
    }

    /// `value`, or the error of the lowest failed place.
    fn finish<T>(self, value: T) -> Result<T, E> {
        let lowest = self.0.into_inner().unwrap_or_else(PoisonError::into_inner);
        match lowest {
            Some((_, error)) => Err(error),
            None => Ok(value),
        }
    }
}

/// The parallel iterators' traits and adapters.
pub mod iter {
    use super::Failed;

    /// An iterator whose items are worked on by several threads at once.
    pub trait ParallelIterator: Sized + Send {
        /// What the iterator gives.
        type Item: Send;

        /// Runs `each` once on every item, with the item's place in the input and the state of
        /// the thread it runs on, which `new` made; returns every thread's state. An `each` that
        /// returns `false` has failed: every item at a lower place still runs, and the items at
        /// higher places that have not started may never run. The other methods are written
        /// with this one; rayon has `drive_unindexed` in its place.
        fn drive<S, N, E>(self, new: N, each: E) -> Vec<S>
        where
            S: Send,
            N: Fn() -> S + Sync,
            E: Fn(&mut S, usize, Self::Item) -> bool + Sync;

        /// The iterator of `map_op`'s results, in the items' order.
        fn map<F, R>(self, map_op: F) -> Map<Self, F>
        where
            F: Fn(Self::Item) -> R + Sync + Send,
            R: Send,
        {
            Map { base: self, map_op }
        }

        /// Runs `op` on every item. Once one fails, the items not started yet are left out
        /// and the error is returned: of several, the one of the first item in input order.
        fn try_for_each<OP, E>(self, op: OP) -> Result<(), E>
        where
            OP: Fn(Self::Item) -> Result<(), E> + Sync + Send,
            E: Send,
        {
            let failed = Failed::new();
            self.drive(|| (), |(), at, item| failed.keep(at, op(item)).is_some());
            failed.finish(())
        }

        /// The items as a collection, in input order.
        fn collect<C>(self) -> C
        where
            C: FromParallelIterator<Self::Item>,
        {
            C::from_par_iter(self)
        }
    }

    /// A parallel iterator that knows how many items it has and each one's place. Every
    /// iterator of this shim is one.
    pub trait IndexedParallelIterator: ParallelIterator {}

    /// A value that a parallel iterator can be made of.
    pub trait IntoParallelIterator {
        /// The parallel iterator.
        type Iter: ParallelIterator<Item = Self::Item>;
        /// What it gives.
        type Item: Send;

        /// The value's items as a parallel iterator.
        fn into_par_iter(self) -> Self::Iter;
    }

    impl<T: ParallelIterator> IntoParallelIterator for T {
        type Iter = T;
        type Item = T::Item;

        fn into_par_iter(self) -> T {
            self
        }
    }

    /// A value whose items a parallel iterator can borrow: `par_iter`.
    pub trait IntoParallelRefIterator<'data> {
        /// The parallel iterator.
        type Iter: ParallelIterator<Item = Self::Item>;
        /// What it gives: a reference to an item.
        type Item: Send + 'data;

        /// The value's items, borrowed, as a parallel iterator.
        fn par_iter(&'data self) -> Self::Iter;
    }

    impl<'data, I: 'data + ?Sized> IntoParallelRefIterator<'data> for I
    where
        &'data I: IntoParallelIterator,
    {
        type Iter = <&'data I as IntoParallelIterator>::Iter;
        type Item = <&'data I as IntoParallelIterator>::Item;

        fn par_iter(&'data self) -> Self::Iter {
            self.into_par_iter()
        }
    }

    /// A collection that a parallel iterator's items make.
    pub trait FromParallelIterator<T>
    where
        T: Send,
    {
        /// The collection of `par_iter`'s items.
        fn from_par_iter<I>(par_iter: I) -> Self
        where
            I: IntoParallelIterator<Item = T>;
    }

    /// Items that followed one another in the input, on one thread.
    struct Run<T> {
        start: usize,
        items: Vec<T>,
    }

    /// The items in input order.
    impl<T: Send> FromParallelIterator<T> for Vec<T> {
        fn from_par_iter<I>(par_iter: I) -> Self
        where
            I: IntoParallelIterator<Item = T>,
        {
            let states = par_iter.into_par_iter().drive(Vec::new, |runs, at, item| {
                match runs.last_mut() {
                    Some(Run { start, items }) if *start + items.len() == at => items.push(item),
                    _ => runs.push(Run {
                        start: at,
                        items: vec![item],
                    }),
                }
                true
            });
            let mut runs: Vec<Run<T>> = states.into_iter().flatten().collect();
            runs.sort_unstable_by_key(|run| run.start);
            let mut runs = runs.into_iter();
            let Some(first) = runs.next() else {
                return Vec::new();
            };
            let mut all = first.items;
            for run in runs {
                all.extend(run.items);
            }
            all
        }
    }

    /// The collection of the `Ok` values if every item is one. Else an error: of several, the
    /// one of the first item in input order. The items not started when one fails are left
    /// out.
    impl<C, T, E> FromParallelIterator<Result<T, E>> for Result<C, E>
    where
        C: FromParallelIterator<T>,
        T: Send,
        E: Send,
    {
        fn from_par_iter<I>(par_iter: I) -> Self
        where
            I: IntoParallelIterator<Item = Result<T, E>>,
        {
            let failed = Failed::new();
            let collection = C::from_par_iter(Oks {
                base: par_iter.into_par_iter(),
                failed: &failed,
            });
            failed.finish(collection)
        }
    }

    /// The `Ok` values of `base`; an `Err` fails the call and goes to `failed`.
    struct Oks<'a, I, E> {
        base: I,
        failed: &'a Failed<E>,
    }

    impl<I, T, E> ParallelIterator for Oks<'_, I, E>
    where
        I: ParallelIterator<Item = Result<T, E>>,
        T: Send,
        E: Send,
    {
        type Item = T;

        fn drive<S, N, G>(self, new: N, each: G) -> Vec<S>
        where
            S: Send,
            N: Fn() -> S + Sync,
            G: Fn(&mut S, usize, T) -> bool + Sync,
        {
            let failed = self.failed;
            self.base.drive(new, |state, at, item| {
                failed
                    .keep(at, item)
                    .is_some_and(|value| each(state, at, value))
            })
        }
    }

    /// The results of `map_op` on the items of `base`: what [`ParallelIterator::map`] returns.
    #[derive(Clone, Debug)]
    pub struct Map<I, F> {
        base: I,
        map_op: F,
    }

    impl<I, F, R> ParallelIterator for Map<I, F>
    where
        I: ParallelIterator,
        F: Fn(I::Item) -> R + Sync + Send,
        R: Send,
    {
        type Item = R;

        fn drive<S, N, E>(self, new: N, each: E) -> Vec<S>
        where
            S: Send,
            N: Fn() -> S + Sync,
            E: Fn(&mut S, usize, R) -> bool + Sync,
        {
            let map_op = self.map_op;
            self.base
                .drive(new, |state, at, item| each(state, at, map_op(item)))
        }
    }

    impl<I, F, R> IndexedParallelIterator for Map<I, F>
    where
        I: IndexedParallelIterator,
        F: Fn(I::Item) -> R + Sync + Send,
        R: Send,
    {
    }
}

/// The traits a parallel call needs in scope.
pub mod prelude {
    pub use super::iter::{
        FromParallelIterator, IndexedParallelIterator, IntoParallelIterator,
        IntoParallelRefIterator, ParallelIterator,
    };
}

/// Parallel iterators over slices.
pub mod slice {
    use super::iter::{IndexedParallelIterator, IntoParallelIterator, ParallelIterator};

    /// The items of a slice, borrowed: what `par_iter` returns.
    #[derive(Debug)]
    pub struct Iter<'data, T> {
        slice: &'data [T],
    }

    impl<'data, T: Sync> ParallelIterator for Iter<'data, T> {
        type Item = &'data T;

        fn drive<S, N, E>(self, new: N, each: E) -> Vec<S>
        where
            S: Send,
            N: Fn() -> S + Sync,
            E: Fn(&mut S, usize, &'data T) -> bool + Sync,
        {
            super::run(self.slice.iter(), self.slice.len(), &new, &each)
        }
    }

    impl<T: Sync> IndexedParallelIterator for Iter<'_, T> {}

    impl<'data, T: Sync> IntoParallelIterator for &'data [T] {
        type Iter = Iter<'data, T>;
        type Item = &'data T;

        fn into_par_iter(self) -> Iter<'data, T> {
            Iter { slice: self }
        }
    }

    impl<'data, T: Sync> IntoParallelIterator for &'data Vec<T> {
        type Iter = Iter<'data, T>;
        type Item = &'data T;

        fn into_par_iter(self) -> Iter<'data, T> {
            Iter { slice: self }
        }
    }

    /// A reference to a borrowed slice: what `par_iter` on a `&[T]` asks for where the slice
    /// itself cannot be the type that `IntoParallelRefIterator` is implemented for, as under
    /// Rattle. The crate has no such impl and needs none: rustc reaches the slice's own.
    impl<'data, T: Sync> IntoParallelIterator for &'data &[T] {
        type Iter = Iter<'data, T>;
        type Item = &'data T;

        fn into_par_iter(self) -> Iter<'data, T> {
            Iter { slice: self }
        }
    }
}

/// Parallel iterators over vectors.
pub mod vec {
    use super::iter::{IndexedParallelIterator, IntoParallelIterator, ParallelIterator};

    /// The items of a `Vec`, moved out of it: what `into_par_iter` returns.
    #[derive(Debug)]
    pub struct IntoIter<T> {
        vec: Vec<T>,
    }

    impl<T: Send> ParallelIterator for IntoIter<T> {
        type Item = T;

        fn drive<S, N, E>(self, new: N, each: E) -> Vec<S>
        where
            S: Send,
            N: Fn() -> S + Sync,
            E: Fn(&mut S, usize, T) -> bool + Sync,
        {
            let len = self.vec.len();
            super::run(self.vec.into_iter(), len, &new, &each)
        }
    }

    impl<T: Send> IndexedParallelIterator for IntoIter<T> {}

    impl<T: Send> IntoParallelIterator for Vec<T> {
        type Iter = IntoIter<T>;
        type Item = T;

        fn into_par_iter(self) -> IntoIter<T> {
            IntoIter { vec: self }
        }
    }
}

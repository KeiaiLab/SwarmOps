//! Running a test's cases: the generator, the settings, a case's outcome and the loop over the
//! cases.

use super::strategy::Strategy;
use std::cell::RefCell;
use std::fmt;

/// The variable that holds the case count of a test whose settings name none.
const CASES: &str = "PROPTEST_CASES";

/// The variable that holds a number to mix into every test's seed.
const RNG_SEED: &str = "PROPTEST_RNG_SEED";

/// The case count when nothing sets one.
const DEFAULT_CASES: u32 = 256;

/// A source of random bits.
pub trait Rng {
    /// The next 32 bits.
    fn next_u32(&mut self) -> u32;

    /// The next 64 bits.
    fn next_u64(&mut self) -> u64;

    /// Fills `dest` with the next bytes.
    fn fill_bytes(&mut self, dest: &mut [u8]);
}

/// The algorithm a generator is asked for. This shim has one generator, which is none of
/// proptest's, and gives it whatever is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RngAlgorithm {
    /// proptest's `XorShift`.
    XorShift,
    /// proptest's `ChaCha`.
    ChaCha,
}

/// The generator every value is drawn from: SplitMix64, whose state is one number, so that a
/// copy of it draws the same values again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestRng {
    state: u64,
}

impl TestRng {
    /// A generator that gives the same bits in every run. proptest has this function; the
    /// bits are not proptest's.
    pub fn deterministic_rng(_algorithm: RngAlgorithm) -> Self {
        Self::seeded(0x5eed_5eed_5eed_5eed)
    }

    /// The generator that `seed` starts. This shim's own.
    pub fn seeded(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The state: the seed of a generator that draws what this one is about to. This shim's own.
    pub fn state(&self) -> u64 {
        self.state
    }

    /// A number below `bound`, each as likely as the others. This shim's own.
    ///
    /// # Panics
    ///
    /// If `bound` is 0.
    pub fn below(&mut self, bound: u64) -> u64 {
        assert!(bound > 0, "proptest shim: no number is below 0");
        // The draws at or above the last multiple of the bound would favour the low numbers.
        let excess = (u64::MAX % bound + 1) % bound;
        loop {
            let bits = self.next_u64();
            if bits <= u64::MAX - excess {
                return bits % bound;
            }
        }
    }

    /// A number from `low` to `high`, both included: either end one time in eight each, else
    /// any of them. This is how every size is drawn. This shim's own.
    ///
    /// # Panics
    ///
    /// If `high` is below `low`.
    pub fn size_between(&mut self, low: usize, high: usize) -> usize {
        assert!(
            low <= high,
            "proptest shim: the size range {low}..={high} is empty"
        );
        match self.below(8) {
            0 => low,
            1 => high,
            _ => {
                let width = u64::try_from(high - low).expect("a size fits in 64 bits");
                let offset = if width == u64::MAX {
                    self.next_u64()
                } else {
                    self.below(width + 1)
                };
                low + usize::try_from(offset).expect("an offset within the range fits a size")
            }
        }
    }
}

impl Rng for TestRng {
    fn next_u32(&mut self) -> u32 {
        let [.., a, b, c, d] = self.next_u64().to_le_bytes();
        u32::from_le_bytes([a, b, c, d])
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for chunk in dest.chunks_mut(8) {
            let bytes = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

/// Why a case was rejected or failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    text: String,
}

impl Reason {
    /// The reason's text.
    pub fn message(&self) -> &str {
        &self.text
    }
}

impl From<&'static str> for Reason {
    fn from(text: &'static str) -> Self {
        Self {
            text: text.to_owned(),
        }
    }
}

impl From<String> for Reason {
    fn from(text: String) -> Self {
        Self { text }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// How a case ended other than well.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TestCaseError {
    /// The inputs are not ones the test is about: another case is drawn in this one's place.
    Reject(Reason),
    /// The property does not hold of the inputs: the test fails.
    Fail(Reason),
}

impl TestCaseError {
    /// The error of a case whose inputs the test is not about.
    pub fn reject<R: Into<Reason>>(reason: R) -> Self {
        Self::Reject(reason.into())
    }

    /// The error of a case the property does not hold of.
    pub fn fail<R: Into<Reason>>(reason: R) -> Self {
        Self::Fail(reason.into())
    }
}

impl fmt::Display for TestCaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reject(reason) => write!(f, "Input rejected at {reason}"),
            Self::Fail(reason) => write!(f, "Case failed: {reason}"),
        }
    }
}

impl std::error::Error for TestCaseError {}

/// A test's settings: `ProptestConfig` in the prelude. Of proptest's, the two this shim acts on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Config {
    /// How many cases have to pass for the test to pass.
    pub cases: u32,
    /// How many cases may be rejected, over the whole test, before it fails for that.
    pub max_global_rejects: u32,
}

impl Config {
    /// The default settings with this case count, whatever `PROPTEST_CASES` holds.
    pub fn with_cases(cases: u32) -> Self {
        Self {
            cases,
            max_global_rejects: 1024,
        }
    }
}

impl Default for Config {
    /// The settings of a test that names none: as many cases as `PROPTEST_CASES` says when
    /// this is called, else 256.
    fn default() -> Self {
        Self::with_cases(cases_from_env(std::env::var(CASES).ok().as_deref()))
    }
}

/// The case count that `value`, what `PROPTEST_CASES` holds if it is set, asks for; 256 if it is
/// not set. This shim's own: proptest reads the variable itself.
///
/// # Panics
///
/// If the value is no number of 32 bits. proptest warns and goes on with 256.
pub fn cases_from_env(value: Option<&str>) -> u32 {
    match value {
        None => DEFAULT_CASES,
        Some(text) => text.parse().unwrap_or_else(|_| {
            panic!("proptest shim: {CASES} holds {text:?}, which is no case count")
        }),
    }
}

/// The seed of the test called `name`: a hash of the name (FNV-1a), with the number that
/// `rng_seed`, what `PROPTEST_RNG_SEED` holds if it is set, spells mixed in. This shim's own.
///
/// # Panics
///
/// If `rng_seed` is no number of 64 bits.
pub fn seed_of(name: &str, rng_seed: Option<&str>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    match rng_seed {
        None => hash,
        Some(text) => {
            let extra: u64 = text.parse().unwrap_or_else(|_| {
                panic!("proptest shim: {RNG_SEED} holds {text:?}, which is no seed")
            });
            let mut mixer = TestRng::seeded(hash ^ extra);
            mixer.next_u64()
        }
    }
}

/// A test that did not pass, as text: the reason, the case and the seed, and for a failed case
/// its inputs as they were drawn. They are not shrunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestFailure {
    message: String,
}

impl TestFailure {
    /// The whole text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for TestFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TestFailure {}

/// The inputs of the case that the generator `before` draws, as text. The strategies draw the
/// same values from the same generator, so the case is drawn again, not kept.
fn inputs_of<S: Strategy>(strategy: &S, before: &TestRng) -> String {
    match strategy.generate(&mut before.clone()) {
        Ok(value) => format!("{value:#?}"),
        Err(reason) => format!("(not drawn again: {reason})"),
    }
}

/// Prints a case's inputs if it is dropped while a panic unwinds: the body's panic is not
/// caught, so this is where its inputs are still known.
struct OnPanic<'a, S: Strategy> {
    strategy: &'a S,
    before: TestRng,
    name: &'a str,
    parameters: &'a str,
    case: u64,
    seed: u64,
}

impl<S: Strategy> Drop for OnPanic<'_, S> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "proptest shim: {} panicked in case {} (seed {:#018x}, the case's own {:#018x}).\n\
                 Inputs, as drawn and not shrunk:\n({}) = {}",
                self.name,
                self.case,
                self.seed,
                self.before.state(),
                self.parameters,
                inputs_of(self.strategy, &self.before),
            );
        }
    }
}

/// Runs `test` over cases drawn from `strategy` until as many have passed as `config` asks, and
/// says how the first failing case failed, or that too many cases were rejected. `name` gives
/// the seed ([`seed_of`]); `parameters` is the text that names the inputs in a failure. This
/// shim's own: [`proptest!`](super::proptest) calls it through [`run`].
pub fn check<S, F>(
    config: &Config,
    name: &str,
    parameters: &str,
    strategy: &S,
    test: F,
) -> Result<(), TestFailure>
where
    S: Strategy,
    F: Fn(S::Value) -> Result<(), TestCaseError>,
{
    let seed = seed_of(name, std::env::var(RNG_SEED).ok().as_deref());
    let mut rng = TestRng::seeded(seed);
    let mut passed: u32 = 0;
    let mut rejected: u32 = 0;
    let mut case: u64 = 0;
    while passed < config.cases {
        case += 1;
        let before = rng.clone();
        let outcome = match strategy.generate(&mut rng) {
            Ok(value) => {
                let on_panic = OnPanic {
                    strategy,
                    before: before.clone(),
                    name,
                    parameters,
                    case,
                    seed,
                };
                let outcome = test(value);
                drop(on_panic);
                outcome
            }
            Err(reason) => Err(TestCaseError::Reject(reason)),
        };
        match outcome {
            Ok(()) => passed += 1,
            Err(TestCaseError::Reject(reason)) => {
                rejected += 1;
                if rejected > config.max_global_rejects {
                    return Err(TestFailure {
                        message: format!(
                            "Test aborted: {name} rejected {rejected} cases, more than the {} \
                             allowed, with {passed} of {} passed (seed {seed:#018x}); the last \
                             for: {reason}",
                            config.max_global_rejects, config.cases,
                        ),
                    });
                }
            }
            Err(TestCaseError::Fail(reason)) => {
                return Err(TestFailure {
                    message: format!(
                        "Test failed: {reason}.\n{name} failed in case {case} (seed \
                         {seed:#018x}, the case's own {:#018x}), after {passed} passed.\n\
                         Inputs, as drawn and not shrunk:\n({parameters}) = {}",
                        before.state(),
                        inputs_of(strategy, &before),
                    ),
                });
            }
        }
    }
    Ok(())
}

thread_local! {
    /// The failures [`run`] kept on this thread in place of its panic, while a call of
    /// [`failures_of`] runs on it; `None` outside one.
    static KEPT: RefCell<Option<Vec<TestFailure>>> = const { RefCell::new(None) };
}

/// Puts back, when dropped, what [`KEPT`] held before a call of [`failures_of`]: also when
/// what that call runs panics and the panic unwinds.
struct Restore(Option<Vec<TestFailure>>);

impl Drop for Restore {
    fn drop(&mut self) {
        let before = self.0.take();
        KEPT.with(|kept| *kept.borrow_mut() = before);
    }
}

/// Runs `tests`, which calls functions that [`proptest!`](super::proptest) made (or holds its
/// closure form), and gives the failure of each that did not pass, in the order they ran:
/// [`TestFailure`]'s text is, to the letter, what the function panics with when it is called
/// outside this one. While `tests` runs, on its thread alone, such a function returns where it
/// would have panicked. This shim's own: it is how a test reads a failure where a panic ends the
/// process, and so cannot be caught.
pub fn failures_of(tests: impl FnOnce()) -> Vec<TestFailure> {
    let before = KEPT.with(|kept| kept.borrow_mut().replace(Vec::new()));
    let restore = Restore(before);
    tests();
    let failures = KEPT.with(|kept| kept.borrow_mut().take());
    drop(restore);
    failures.expect("only failures_of takes the failures it keeps")
}

/// [`check`], with a panic for a test that does not pass.
///
/// # Panics
///
/// If a case fails, or too many are rejected: with [`TestFailure`]'s text. Inside
/// [`failures_of`] it keeps the failure and returns instead.
pub fn run<S, F>(config: &Config, name: &str, parameters: &str, strategy: &S, test: F)
where
    S: Strategy,
    F: Fn(S::Value) -> Result<(), TestCaseError>,
{
    if let Err(failure) = check(config, name, parameters, strategy, test) {
        let failure = KEPT.with(|kept| match kept.borrow_mut().as_mut() {
            Some(failures) => {
                failures.push(failure);
                None
            }
            None => Some(failure),
        });
        if let Some(failure) = failure {
            panic!("{failure}");
        }
    }
}

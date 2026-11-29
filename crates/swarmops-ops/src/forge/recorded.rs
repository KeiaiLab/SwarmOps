//! A recorded-answer transport for the tests of the forge client (M41-2): no process and no
//! network. A test queues answers ([`Recorded::answer`], [`Recorded::fail`]); each request
//! takes the next one and is recorded as it was made ([`Recorded::calls`]). A request with no
//! answer queued gets no answer, as a curl that reaches nothing.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

use super::{ForgeAnswer, ForgeCall, ForgeFailed, ForgeTransport, Method};

/// One request the double received: what a transport would have sent.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecordedCall {
    /// Its method.
    pub method: Method,
    /// Its address.
    pub address: String,
    /// Whether it was to speak https.
    pub https: bool,
    /// Its `Authorization` header's value, the token in it.
    pub header: String,
    /// Its body.
    pub body: Option<String>,
}

impl fmt::Debug for RecordedCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordedCall")
            .field("method", &self.method)
            .field("address", &self.address)
            .field("https", &self.https)
            .field("header", &"<redacted>")
            .field("body_bytes", &self.body.as_ref().map(String::len))
            .finish()
    }
}

/// What the next request gets.
enum Next {
    Answer(ForgeAnswer),
    Fail(&'static str, i32),
}

/// The double: the answers queued, and the requests made.
#[derive(Default)]
pub struct Recorded {
    answers: Mutex<VecDeque<Next>>,
    calls: Mutex<Vec<RecordedCall>>,
}

impl Recorded {
    /// A double with no answer queued.
    pub fn new() -> Recorded {
        Recorded::default()
    }

    /// Queues an HTTP answer of `status` with `body` for the next request without one.
    pub fn answer(&self, status: u16, body: &str) -> &Recorded {
        let answer = ForgeAnswer::new(status, body.as_bytes().to_vec());
        self.queue(Next::Answer(answer))
    }

    /// Queues no answer for the next request: curl's `cause` and exit code `exit`.
    pub fn fail(&self, cause: &'static str, exit: i32) -> &Recorded {
        self.queue(Next::Fail(cause, exit))
    }

    /// The requests made so far, in order.
    pub fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().expect("the calls' lock").clone()
    }

    fn queue(&self, next: Next) -> &Recorded {
        self.answers
            .lock()
            .expect("the answers' lock")
            .push_back(next);
        self
    }
}

impl ForgeTransport for Recorded {
    fn send(&self, call: &ForgeCall<'_>) -> Result<ForgeAnswer, ForgeFailed> {
        self.calls
            .lock()
            .expect("the calls' lock")
            .push(RecordedCall {
                method: call.method(),
                address: call.address().to_owned(),
                https: call.is_https(),
                header: call.secret_header(),
                body: call.body().map(str::to_owned),
            });
        match self.answers.lock().expect("the answers' lock").pop_front() {
            Some(Next::Answer(answer)) => Ok(answer),
            Some(Next::Fail(cause, exit)) => Err(ForgeFailed::Network {
                cause,
                exit: Some(exit),
            }),
            None => Err(ForgeFailed::Network {
                cause: "disconnected",
                exit: None,
            }),
        }
    }
}

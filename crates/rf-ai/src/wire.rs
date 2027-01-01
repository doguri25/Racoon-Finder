//! The way to a service: a [`Call`] goes out, a [`Head`] and the bytes of a body come back. In the app it
//! is [`Curl`]. The tests have their own, and reach nobody.

mod curl;
mod head;

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use rf_core::Secret;
use rf_vfs::CancelToken;
use zeroize::Zeroizing;

use crate::{Service, Trouble};

pub use curl::Curl;

/// How often something that waits looks at whether it is stopped.
const POLL: Duration = Duration::from_millis(100);

pub(crate) enum Verb {
    Get,
    Post(Vec<u8>),
}

/// One request. Only this crate makes one, and it goes to one of the three services.
pub struct Call {
    service: Service,
    path: &'static str,
    /// The key is among them.
    headers: Vec<(&'static str, Zeroizing<String>)>,
    verb: Verb,
    streams: bool,
}

impl Call {
    /// Asks for the models that `key` can use. Nothing is billed for it.
    pub(crate) fn models(service: Service, key: &Secret) -> Call {
        let speaks = service.speaks();
        Call {
            service,
            path: speaks.models_path(),
            headers: speaks.headers(key),
            verb: Verb::Get,
            streams: false,
        }
    }

    /// Sends the question `body`.
    pub(crate) fn question(service: Service, key: &Secret, body: Vec<u8>, streams: bool) -> Call {
        let speaks = service.speaks();
        let mut headers = speaks.headers(key);
        let mut add = |name, value: &str| headers.push((name, Zeroizing::new(value.to_owned())));
        add("content-type", "application/json");
        if streams {
            add("accept", "text/event-stream");
        }
        Call {
            service,
            path: speaks.path(),
            headers,
            verb: Verb::Post(body),
            streams,
        }
    }

    pub fn service(&self) -> Service {
        self.service
    }

    pub fn path(&self) -> &'static str {
        self.path
    }

    /// The JSON that is sent. `None`: the list of models is asked for, and nothing is sent.
    pub fn body(&self) -> Option<&[u8]> {
        match &self.verb {
            Verb::Get => None,
            Verb::Post(body) => Some(body),
        }
    }

    /// Whether the answer is to come bit by bit.
    pub fn streams(&self) -> bool {
        self.streams
    }
}

/// Without the headers, where the key is, and without what is asked.
impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call")
            .field("service", &self.service)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// What is read of the head of an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// How long the service asks to wait before the next request.
    pub retry_after: Option<Duration>,
}

/// The way to the services.
pub trait Wire: Send + Sync {
    /// Sends `call`, and waits for all of the answer. `hear` gets its body as it comes, that of an error too.
    fn send(
        &self,
        call: &Call,
        hear: &mut dyn FnMut(&[u8]),
        cancel: &CancelToken,
    ) -> Result<Head, Trouble>;

    /// Waits for `time` before a request is sent again.
    fn wait(&self, time: Duration, cancel: &CancelToken) -> Result<(), Trouble> {
        let begun = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Err(Trouble::Stopped);
            }
            let left = time.saturating_sub(begun.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(POLL));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_shows_neither_key_nor_text() {
        let key = Secret::new("TEST-0123456789".to_owned());
        for service in Service::ALL {
            let call = Call::question(service, &key, b"{\"text\":\"LEAK\"}".to_vec(), true);
            for shown in [format!("{call:?}"), format!("{call:#?}")] {
                assert!(shown.contains(call.path()), "{shown}");
                assert!(!shown.contains("TEST-"), "{shown}");
                assert!(!shown.contains("LEAK"), "{shown}");
            }
        }
    }

    #[test]
    fn a_wait_that_is_stopped_ends() {
        struct Nowhere;
        impl Wire for Nowhere {
            fn send(
                &self,
                _: &Call,
                _: &mut dyn FnMut(&[u8]),
                _: &CancelToken,
            ) -> Result<Head, Trouble> {
                Err(Trouble::Offline)
            }
        }
        let cancel = CancelToken::new();
        assert_eq!(Nowhere.wait(Duration::from_millis(1), &cancel), Ok(()));
        cancel.cancel();
        assert_eq!(
            Nowhere.wait(Duration::from_hours(1), &cancel),
            Err(Trouble::Stopped)
        );
    }
}

//! Why there is no answer: a kind, and never the words of a service or of curl.

use std::time::Duration;

/// Why there is no answer. It has no text of a service: what a service says of a wrong key repeats parts
/// of the key, and other messages can quote what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Trouble {
    /// The system has no curl, or it does not start.
    NoCurl,
    /// The service could not be reached.
    Offline,
    /// Nothing came for too long.
    Slow,
    /// The person stopped it.
    Stopped,
    /// The key is wrong, was taken back or is out of date.
    BadKey,
    /// The key may not do this.
    NoPermission,
    /// No money is left.
    NoCredit,
    /// A limit on the spending is reached, which the person or the service has set.
    SpendLimit,
    /// Too many requests in a short time. `after`: how long the service asks to wait.
    TooFast { after: Option<Duration> },
    /// What may be asked in a day for nothing is used up.
    DayQuota,
    /// The service is overloaded or has a fault. With `again` it has not begun with the request, and it
    /// may be sent once more.
    Busy { again: bool },
    /// The model is not there any more, or not for this key.
    NoModel,
    /// More text than the model can read.
    TooLong,
    /// More bytes than the service, or the curl of this computer, takes.
    TooLarge,
    /// The service does not understand the request.
    BadRequest,
    /// The service declined to answer.
    Refused,
    /// The answer had no room to end, and is of no use without its end.
    CutOff,
    /// An answer that is not what was asked for.
    Unusable,
    /// An answer without words.
    Empty,
    /// What came is no answer of this service.
    Broken,
    /// The network is there, and something in it does not let the service through.
    Blocked,
    /// The key is for the whole organization, and not for one workspace.
    KeyScope,
    /// The account keeps nothing, and this model is only for accounts that do.
    Retention,
    /// No way to pay was given yet.
    NoBilling,
    /// The service took the text for personal data.
    Personal,
}

/// What the status of an answer says, when its words say nothing that is known.
pub(crate) fn by_status(status: u16, after: Option<Duration>) -> Trouble {
    match status {
        // No error, and not the one status that an answer has. A service sends nobody elsewhere, so a
        // redirect is of something on the way.
        ..=399 => Trouble::Broken,
        401 => Trouble::BadKey,
        402 => Trouble::NoCredit,
        403 => Trouble::NoPermission,
        404 => Trouble::NoModel,
        413 => Trouble::TooLarge,
        429 => Trouble::TooFast { after },
        503 | 529 => Trouble::Busy { again: true },
        408 | 500.. => Trouble::Busy { again: false },
        _ => Trouble::BadRequest,
    }
}

/// `trouble`, told in the middle of an answer: the service had begun, so nothing is sent again.
pub(crate) fn midway(trouble: Option<Trouble>) -> Trouble {
    match trouble {
        None | Some(Trouble::Busy { .. }) => Trouble::Busy { again: false },
        Some(trouble) => trouble,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_alone_says_enough() {
        let after = Some(Duration::from_secs(7));
        for (status, kind) in [
            (400, Trouble::BadRequest),
            (401, Trouble::BadKey),
            (402, Trouble::NoCredit),
            (403, Trouble::NoPermission),
            (404, Trouble::NoModel),
            (408, Trouble::Busy { again: false }),
            (413, Trouble::TooLarge),
            (418, Trouble::BadRequest),
            (429, Trouble::TooFast { after }),
            (500, Trouble::Busy { again: false }),
            (502, Trouble::Busy { again: false }),
            (503, Trouble::Busy { again: true }),
            (504, Trouble::Busy { again: false }),
            (529, Trouble::Busy { again: true }),
            (599, Trouble::Busy { again: false }),
            // A service sends nobody elsewhere: the key does not go along, and there is no answer.
            (302, Trouble::Broken),
            (204, Trouble::Broken),
            (0, Trouble::Broken),
        ] {
            assert_eq!(by_status(status, after), kind, "{status}");
        }
    }
}

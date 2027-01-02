//! [`Desk`]: the keys of the services of AI, and what is asked of them right now. The app has one, for all of
//! its windows.
//!
//! An errand goes in this order, on a worker of the window: [`Desk::unlock`], then what is to go out is
//! gathered and shown, and once the person has agreed to it, [`Desk::run`]. The system may have to ask the
//! person about the key, and that is not to come unasked for: the first `unlock` does not let it, and says
//! [`NoAnswer::MustAsk`].
//!
//! - **A key is in memory from the first time it is needed until AI is switched off, the key is forgotten
//!   or another is given, the service says that it is wrong, or the app ends.** One that comes from the
//!   store after that, because the system's question was open all the while, does not go into memory.
//! - **Whether something may still go, with which key, and that it goes** is one look at the desk
//!   ([`Desk::begin`]). So [`Desk::stop_all`] comes before all of it, and nothing goes, or after it, and
//!   what goes is stopped. The last look before curl starts is that of `rf_ai`.
//! - **The end of the app waits for what goes**, which ends within a moment once it is stopped, and never for
//!   the store: a question of the system can stay open for as long as the person likes.
//! - **The removal of the app waits for the store too** ([`Desk::forget_all`]): a key that somebody has just
//!   given is not to come after the others are gone.
//!
//! Everything here but [`Desk::open`] and [`Desk::stop_all`] waits for the store or for a service, so it is
//! a worker's. Nothing here tells a key, a text or a name to anybody else, and the log gets only the kind of
//! an error.

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rf_ai::{
    Agreed, Call, Checked, Client, Found, Head, Outgoing, Service, Spent, Step, Trouble, Veil,
    Wire, key_from,
};
use rf_core::Secret;
use rf_platform::secrets::{InMemory, NoSecret, SecretStore};
use rf_vfs::CancelToken;

use crate::stopping::{Stopping, is_running};

/// The name in the store of what says that the key of Gemini is paid for. Without it the key is a free one,
/// and what is sent with it can be read by people.
const BILLED: &str = "ai.gemini-billed";

/// The name of the key of `service` in the store.
fn name_of(service: Service) -> String {
    format!("ai.{}", service.id())
}

/// What became of a key that was given ([`Desk::keep`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Given {
    pub kept: Kept,
    /// The system's store still has the key from before: it did not go, or nothing was done. It is there when
    /// the app runs again, and can be forgotten as any other ([`Desk::forget`]).
    pub old_stays: bool,
}

/// Where a key that was given is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// The system's store has it.
    Stored,
    /// It is kept until the app ends, as it was wanted, or as this copy of the app keeps nothing longer.
    ThisRun,
    /// It was to be stored and could not be. It is kept until the app ends.
    NotStored,
    /// The desk was closed, or everything was stopped before it could be kept, and it is gone.
    Nowhere,
}

/// Why there is no answer.
#[derive(Debug)]
pub enum NoAnswer {
    /// There is no key for the service.
    NoKey,
    /// There is one, and it cannot be had: the person did not allow it, the store failed, or what it has is
    /// no key.
    KeyKept,
    /// The system has to ask the person about the key. [`Desk::unlock`] does it once they know.
    MustAsk,
    /// What was agreed to is not what would happen now: another service is chosen, or the key is gone,
    /// or one that is not paid for came in the place of one that is, or the other way round. Nothing went.
    Changed(Box<Outgoing>),
    Trouble(Trouble),
}

impl From<Trouble> for NoAnswer {
    fn from(trouble: Trouble) -> NoAnswer {
        NoAnswer::Trouble(trouble)
    }
}

pub struct Desk {
    /// The system's store, or one in memory where nothing is to stay.
    store: Arc<dyn SecretStore>,
    /// The keys that are for this run alone. The names are those of the store.
    run_only: InMemory,
    client: Client,
    /// Held for as long as a store is asked, and with it the person: so a key is read once when two windows
    /// want it, and is not given or forgotten in the middle of it. Never for the window's thread.
    asking: Mutex<()>,
    /// Never held while something is waited for.
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    /// AI is on, and the app does not end.
    is_open: bool,
    /// How often everything was stopped. What began before the last time goes on no more.
    stops: u64,
    keys: HashMap<Service, Key>,
    /// How many keys there were in `keys`, which gives each its number.
    count: u64,
    going: Vec<Going>,
}

#[derive(Clone)]
struct Key {
    secret: Secret,
    /// Nothing is paid for it: of Gemini alone.
    is_free: bool,
    number: u64,
}

/// What is asked right now.
struct Going {
    service: Service,
    cancel: CancelToken,
    done: Receiver<()>,
}

/// The right to ask with a key, for as long as it is there. The key goes before the other end hears of it.
struct Turn {
    key: Key,
    _done: Sender<()>,
}

impl Now {
    /// What began when everything had been stopped `stops` times may go on.
    fn goes_on(&self, stops: u64) -> bool {
        self.is_open && self.stops == stops
    }

    fn put(&mut self, service: Service, secret: Secret, is_free: bool) {
        self.count += 1;
        let number = self.count;
        let key = Key {
            secret,
            is_free,
            number,
        };
        self.keys.insert(service, key);
    }

    /// Stops what goes and has to do with `is_meant`, and gives what to wait for.
    fn stop(&mut self, is_meant: impl Fn(Service) -> bool) -> Vec<Receiver<()>> {
        let (stopped, going) = self
            .going
            .drain(..)
            .partition::<Vec<_>, _>(|going| is_meant(going.service));
        self.going = going;
        let stopped = stopped.into_iter().map(|going| {
            going.cancel.cancel();
            going.done
        });
        stopped.collect()
    }
}

impl fmt::Debug for Desk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Desk").finish_non_exhaustive()
    }
}

impl Desk {
    /// A desk with the keys of `store` that asks over `wire`. It is closed: see [`Desk::open`].
    pub fn new(store: Arc<dyn SecretStore>, wire: Arc<dyn Wire>) -> Desk {
        Desk {
            store,
            run_only: InMemory::default(),
            client: Client::new(wire),
            asking: Mutex::default(),
            now: Mutex::default(),
        }
    }

    /// One that reaches no service and no store of the system, for a window without the app around it.
    pub fn apart() -> Desk {
        Desk::new(Arc::new(InMemory::default()), Arc::new(NoWire))
    }

    /// AI is switched on: from now on keys are read and services asked. Until then, and after
    /// [`Desk::stop_all`], everything ends with [`Trouble::Stopped`].
    pub fn open(&self) {
        self.now().is_open = true;
    }

    /// AI is switched off, or the app ends: stops what goes, and forgets the keys in memory, those of this run
    /// among them. Nothing goes any more, and no key comes back into memory. The keys in the store stay.
    ///
    /// Gives what to wait for, which is not for the window's thread. Who only switches off need not wait.
    pub fn stop_all(&self) -> Stopping {
        let mut now = self.now();
        now.is_open = false;
        now.stops += 1;
        now.keys.clear();
        // The names are those of the store, and memory does not fail.
        let _ = self.run_only.forget(BILLED);
        for service in Service::ALL {
            let _ = self.run_only.forget(&name_of(service));
        }
        Stopping::new(now.stop(|_| true))
    }

    /// Whether the keys that are stored are there when the app runs again. This asks nobody.
    pub fn lasts(&self) -> bool {
        self.store.lasts()
    }

    /// Keeps `key` in the place of the one that `service` had: in the system's store when it `stays`, and
    /// else until the app ends, with nothing left in the store. What is left there all the same is told
    /// ([`Given::old_stays`]). A new key of Gemini is a free one until [`Desk::set_billed`] says otherwise.
    ///
    /// Nothing is done on a desk that is closed, or when everything was stopped before its turn came.
    pub fn keep(&self, service: Service, key: Secret, stays: bool) -> Given {
        let stops = self.now().stops;
        let _asking = lock(&self.asking);
        let name = name_of(service);
        // The app may have been removed while this waited, and its keys with it.
        if !self.now().goes_on(stops) {
            return Given {
                kept: Kept::Nowhere,
                old_stays: self.store.is_there(&name),
            };
        }
        self.now().keys.remove(&service);
        // Before the new key, and not stored without it: what is left behind would say that it is paid for.
        let cleared = self.clear(service);
        let old_stays = cleared.is_err() && self.store.is_there(&name);
        let is_wanted = stays && self.store.lasts();
        let stored = cleared.and_then(|()| {
            if is_wanted {
                self.store.save(&name, &key)
            } else {
                Ok(())
            }
        });
        if let Err(error) = stored {
            log("a key was not stored, or not taken out of the store", error);
        }
        let is_stored = is_wanted && stored.is_ok();
        let mut now = self.now();
        if now.goes_on(stops) {
            if !is_stored {
                let _ = self.run_only.save(&name, &key);
            }
            now.put(service, key, service == Service::Gemini);
        } else if !is_stored {
            return Given {
                kept: Kept::Nowhere,
                old_stays,
            };
        }
        let kept = match (is_stored, is_wanted) {
            (true, _) => Kept::Stored,
            (false, true) => Kept::NotStored,
            (false, false) => Kept::ThisRun,
        };
        Given { kept, old_stays }
    }

    /// The app is being removed: stops everything as [`Desk::stop_all`] does, and has `secrets` take all keys
    /// out of the system's store while nothing here asks it. A key that is just being stored is there before
    /// that and goes with the others, and one that waits for its turn is not stored: none is left once this
    /// has said that they are gone. It waits for a question of the system that is open.
    pub fn forget_all(
        &self,
        secrets: impl FnOnce() -> Result<(), NoSecret>,
    ) -> Result<(), NoSecret> {
        // Who has to wait for what goes has done it before.
        drop(self.stop_all());
        let _asking = lock(&self.asking);
        secrets()
    }

    /// Forgets the key of `service`, and stops what goes with it. With an error the store has it still, and
    /// the memory does not.
    pub fn forget(&self, service: Service) -> Result<(), NoSecret> {
        // At once, as the store may have to wait for the person.
        self.wipe(service);
        let _asking = lock(&self.asking);
        let cleared = self.clear(service);
        // One that came from the store in the meantime.
        self.wipe(service);
        cleared
    }

    /// Notes beside the key of Gemini whether it is paid for. With an error it counts as it did before, or as
    /// a free one.
    pub fn set_billed(&self, is_billed: bool) -> Result<(), NoSecret> {
        let count = |is_free| {
            if let Some(key) = self.now().keys.get_mut(&Service::Gemini) {
                key.is_free = is_free;
            }
        };
        if !is_billed {
            count(true);
        }
        let _asking = lock(&self.asking);
        let (store, name) = self.place_of(Service::Gemini);
        if is_billed {
            if !store.is_there(&name) {
                return Err(NoSecret::Missing);
            }
            store.save(BILLED, &Secret::new("1".to_owned()))?;
        } else {
            store.forget(BILLED)?;
        }
        count(!is_billed);
        Ok(())
    }

    /// Whether the key of Gemini counts as one that is paid for, as far as that is known without reading it.
    /// This asks nobody, and waits for the store.
    pub fn is_billed(&self) -> bool {
        // The store can say so still of one that counts as free ([`Desk::set_billed`]).
        let key = self.now().keys.get(&Service::Gemini).cloned();
        let (store, _) = self.place_of(Service::Gemini);
        key.is_none_or(|key| !key.is_free) && store.is_there(BILLED)
    }

    /// Brings the key of `service` into memory, where it stays, and says whether it is a free one. `may_ask`:
    /// the person knows that the system will ask, and waits for it.
    pub fn unlock(&self, service: Service, may_ask: bool) -> Result<bool, NoAnswer> {
        let stops = self.now().stops;
        if let Some(is_free) = self.known(service, stops)? {
            return Ok(is_free);
        }
        let _asking = lock(&self.asking);
        // Another window may have read it, or everything was stopped.
        if let Some(is_free) = self.known(service, stops)? {
            return Ok(is_free);
        }
        let (store, name) = self.place_of(service);
        let secret = store
            .read(&name, may_ask)
            .map_err(|error| match error {
                NoSecret::Missing => NoAnswer::NoKey,
                NoSecret::MustAsk => NoAnswer::MustAsk,
                NoSecret::Refused | NoSecret::Failed(_) => {
                    log("a key was not read", error);
                    NoAnswer::KeyKept
                }
            })
            // The person can have changed it there by hand.
            .and_then(|secret| key_from(secret.expose()).map_err(|_| NoAnswer::KeyKept))?;
        let is_free = service == Service::Gemini && !store.is_there(BILLED);
        let mut now = self.now();
        if !now.goes_on(stops) {
            return Err(Trouble::Stopped.into());
        }
        now.put(service, secret, is_free);
        Ok(is_free)
    }

    /// Looks at the key of `service`: asks the service for what it can do, and one short question.
    pub fn check(&self, service: Service, cancel: &CancelToken) -> Result<Checked, NoAnswer> {
        self.unlock(service, false)?;
        let turn = self.begin(service, cancel)?.ok_or(NoAnswer::NoKey)?;
        let checked = self.client.check(service, &turn.key.secret, cancel);
        self.ended(service, &turn, checked)
    }

    /// Sends what was `agreed` to and waits for the answer. `now` is the service that is chosen now. The
    /// draft comes back ([`NoAnswer::Changed`]) when it was shown for another one, or when what becomes
    /// of it is not what was shown, as the key is a free one now and was not, or is not any more and would cost
    /// something. Another key on the same terms changes nothing of what was shown.
    ///
    /// It does not read the store: a key that is not in memory was taken from there since the draft was
    /// made, and then it comes back too.
    pub fn run(
        &self,
        agreed: Agreed,
        now: Service,
        veil: &dyn Veil,
        tell: &mut dyn FnMut(Step),
        cancel: &CancelToken,
    ) -> Result<(Found, Spent), NoAnswer> {
        let to = agreed.to();
        let turn = self
            .begin(to.service, cancel)?
            .filter(|turn| to.service == now && to.is_free == turn.key.is_free);
        let Some(turn) = turn else {
            return Err(NoAnswer::Changed(Box::new(agreed.into_draft())));
        };
        let found = self
            .client
            .run(agreed, &turn.key.secret, veil, tell, cancel);
        self.ended(to.service, &turn, found)
    }

    /// The right to ask `service`, from now on until it goes. `None`: its key is not in memory.
    fn begin(&self, service: Service, cancel: &CancelToken) -> Result<Option<Turn>, Trouble> {
        let mut now = self.now();
        if !now.is_open || cancel.is_cancelled() {
            return Err(Trouble::Stopped);
        }
        let Some(key) = now.keys.get(&service).cloned() else {
            return Ok(None);
        };
        now.going.retain(|going| is_running(&going.done));
        let (sender, done) = mpsc::channel();
        now.going.push(Going {
            service,
            cancel: cancel.clone(),
            done,
        });
        Ok(Some(Turn { key, _done: sender }))
    }

    /// What was asked in `turn` has ended so. A key that is wrong goes from memory, so that it is read anew: it
    /// may have been put right in the store.
    fn ended<T>(
        &self,
        service: Service,
        turn: &Turn,
        answer: Result<T, Trouble>,
    ) -> Result<T, NoAnswer> {
        if matches!(answer, Err(Trouble::BadKey)) {
            let mut now = self.now();
            // Not the one that was given in the meantime.
            if now.keys.get(&service).map(|key| key.number) == Some(turn.key.number) {
                now.keys.remove(&service);
            }
        }
        answer.map_err(NoAnswer::Trouble)
    }

    /// Whether the key of `service` that is in memory is a free one. `None`: none is.
    fn known(&self, service: Service, stops: u64) -> Result<Option<bool>, Trouble> {
        let now = self.now();
        if now.goes_on(stops) {
            Ok(now.keys.get(&service).map(|key| key.is_free))
        } else {
            Err(Trouble::Stopped)
        }
    }

    /// Takes the key of `service` from memory, and stops what goes with it.
    fn wipe(&self, service: Service) {
        let mut now = self.now();
        now.keys.remove(&service);
        // Nobody waits for it here.
        drop(now.stop(|other| other == service));
    }

    /// Where the key of `service` is kept, and under which name: one of this run comes first.
    fn place_of(&self, service: Service) -> (&dyn SecretStore, String) {
        let name = name_of(service);
        if self.run_only.is_there(&name) {
            (&self.run_only, name)
        } else {
            (self.store.as_ref(), name)
        }
    }

    /// Takes the key of `service` out of both stores, and before it what says that it is paid for: left
    /// alone, that would be said of the next key. One that stays does not keep the other.
    fn clear(&self, service: Service) -> Result<(), NoSecret> {
        let name = name_of(service);
        let billed = (service == Service::Gemini).then_some(BILLED);
        let mut cleared = Ok(());
        for store in [&self.run_only, self.store.as_ref()] as [&dyn SecretStore; 2] {
            for name in billed.into_iter().chain([name.as_str()]) {
                cleared = cleared.and(store.forget(name));
            }
        }
        cleared
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        lock(&self.now)
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The kind of an error, and the number of the system: neither says which key it was.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log(what: &str, error: NoSecret) {
    eprintln!("ai: {what}: {error:?}");
}

/// A way that leads to nobody.
#[derive(Debug)]
struct NoWire;

impl Wire for NoWire {
    fn send(&self, _: &Call, _: &mut dyn FnMut(&[u8]), _: &CancelToken) -> Result<Head, Trouble> {
        Err(Trouble::NoCurl)
    }
}

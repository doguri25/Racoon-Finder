//! All the stores together ([`Index`]), as the threads share them.

use std::fmt;
use std::sync::{Arc, PoisonError, RwLock, RwLockWriteGuard};

use rf_vfs::CancelToken;

use crate::ask::Ask;
use crate::search::{Found, Order, search};
use crate::shared::Shared;
use crate::store::{Item, ItemId, New, Store};

/// How many items of a folder are written in one go.
const AT_ONCE: usize = 1_000;

/// All the stores, one for each top folder, each behind a lock of its own. One thread changes them, any may
/// ask: what two threads change at once in one folder may be lost.
///
/// Nobody holds two of the locks. What takes long is done before one is taken to write, so that a search
/// waits for some milliseconds at most.
#[derive(Default)]
pub struct Index {
    stores: RwLock<Stores>,
}

#[derive(Default)]
struct Stores {
    /// A store that is put in the place of another is a new one behind a new lock: who looks at the other
    /// still has that, with its own ids.
    all: Vec<Arc<Shared>>,
    cleared: bool,
}

/// A store of an [`Index`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StoreId(u32);

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Index")
            .field("stores", &self.all().len())
            .finish_non_exhaustive()
    }
}

impl Index {
    pub fn new() -> Index {
        Index::default()
    }

    /// Adds a store. After [`Index::clear`] it is dropped, and nothing is found by what this gives.
    pub fn add(&self, store: Store) -> StoreId {
        let store = Arc::new(Shared::new(store));
        let mut stores = self.write();
        let id = StoreId(u32::try_from(stores.all.len()).unwrap_or(u32::MAX));
        if !stores.cleared {
            stores.all.push(store);
        }
        id
    }

    /// Puts `store` in the place of the one that `id` is: the same one packed, or read anew.
    pub fn swap(&self, id: StoreId, store: Store) {
        let mut store = Arc::new(Shared::new(store));
        let mut stores = self.write();
        if let Some(there) = stores.all.get_mut(id.0 as usize) {
            std::mem::swap(there, &mut store);
        }
        // The old one is let go of when nobody waits for the lock: that is a lot of memory.
        drop(stores);
    }

    /// Forgets all stores, for good. It waits for nobody: what is asked or changed from now on finds
    /// nothing, and the memory is given back once the last one lets go of it that looks at a store now.
    pub fn clear(&self) {
        let mut stores = self.write();
        stores.cleared = true;
        let all = std::mem::take(&mut stores.all);
        drop(stores);
        drop(all);
    }

    /// Looks at a store. It cannot be changed until `look` is through, but searched. `None` if there is
    /// none.
    pub fn read<T>(&self, id: StoreId, look: impl FnOnce(&Store) -> T) -> Option<T> {
        let store = self.store(id)?;
        let store = store.read();
        Some(look(&store))
    }

    /// Changes a few items of a store. Nobody can ask meanwhile. `None` if there is none.
    pub fn change<T>(&self, id: StoreId, change: impl FnOnce(&mut Store) -> T) -> Option<T> {
        let store = self.store(id)?;
        let mut store = store.write();
        Some(change(&mut store))
    }

    /// [`Store::set_folder`] for a folder of any size: what is to be changed is found out while others may
    /// ask, and then written 1,000 items at a time. `None` if there is no such store, or no more.
    pub fn set_folder(&self, id: StoreId, folder: ItemId, items: Vec<Item>) -> Option<Vec<ItemId>> {
        let items: Vec<New> = items.into_iter().map(New::of).collect();
        let mut folders = Vec::new();
        let changes = self.read(id, |store| store.compare(folder, items))?;
        if let Some(mut changes) = changes {
            while self.change(id, |store| {
                store.apply(folder, &mut changes, AT_ONCE, &mut folders)
            })? {}
        }
        Some(folders)
    }

    /// The memory that all stores take, in bytes.
    pub fn bytes(&self) -> usize {
        self.all().iter().map(|store| store.read().bytes()).sum()
    }

    /// The first `most` of the items that `ask` finds in all stores. `None` once cancelled.
    pub fn search(
        &self,
        ask: &Ask,
        order: Order,
        most: usize,
        cancel: &CancelToken,
    ) -> Option<Found> {
        search(&self.all(), ask, order, most, cancel)
    }

    fn all(&self) -> Vec<Arc<Shared>> {
        let stores = self.stores.read().unwrap_or_else(PoisonError::into_inner);
        stores.all.clone()
    }

    fn store(&self, id: StoreId) -> Option<Arc<Shared>> {
        let stores = self.stores.read().unwrap_or_else(PoisonError::into_inner);
        stores.all.get(id.0 as usize).cloned()
    }

    fn write(&self) -> RwLockWriteGuard<'_, Stores> {
        self.stores.write().unwrap_or_else(PoisonError::into_inner)
    }
}

//! The system's registry of devices (I/O Kit, macOS): what the device files of the volumes stand for.

#![allow(unsafe_code, reason = "I/O Kit FFI")]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::NonNull;

use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};

/// The main port of I/O Kit when nobody asks for another (`kIOMainPortDefault`).
const MAIN_PORT: u32 = 0;

/// The registry's plane of what serves what (`kIOServicePlane`).
const SERVICES: &CStr = c"IOService";

/// Looks at what an entry is served by, and at what that is served by
/// (`kIORegistryIterateRecursively | kIORegistryIterateParents`).
const UPWARDS: u32 = 1 | 2;

/// How far above a volume its disk is looked for. A real one is some ten entries above it.
const MOST_ABOVE: usize = 100;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOBSDNameMatching(
        port: u32,
        options: u32,
        name: *const c_char,
    ) -> Option<NonNull<CFDictionary>>;
    fn IOServiceGetMatchingService(port: u32, matching: NonNull<CFDictionary>) -> u32;
    fn IORegistryEntrySearchCFProperty(
        entry: u32,
        plane: *const c_char,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> Option<NonNull<CFType>>;
    fn IORegistryEntryGetParentEntry(entry: u32, plane: *const c_char, parent: *mut u32) -> c_int;
    fn IORegistryEntryGetRegistryEntryID(entry: u32, id: *mut u64) -> c_int;
    fn IOObjectConformsTo(object: u32, class: *const c_char) -> c_int;
    fn IOObjectRelease(object: u32) -> c_int;
}

/// An entry of the registry.
pub(crate) struct Device(u32);

impl Device {
    /// That of what a volume is mounted from: `/dev/disk3s1s1`.
    pub(crate) fn of(source: &str) -> Option<Device> {
        let name = CString::new(source.strip_prefix("/dev/")?).ok()?;
        // SAFETY: a string that ends in NUL and outlives the call. The dictionary it gives is ours,
        // and goes with the next call.
        let matching = unsafe { IOBSDNameMatching(MAIN_PORT, 0, name.as_ptr()) }?;
        // SAFETY: the dictionary just made, which the call releases.
        let entry = unsafe { IOServiceGetMatchingService(MAIN_PORT, matching) };
        (entry != 0).then_some(Device(entry))
    }

    /// The property `key` of the nearest entry above this one that has it, or its own.
    pub(crate) fn says(&self, key: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(key);
        // SAFETY: a live entry, a plane that ends in NUL, a live string and the usual allocator.
        let found = unsafe {
            IORegistryEntrySearchCFProperty(
                self.0,
                SERVICES.as_ptr(),
                &key,
                std::ptr::null(),
                UPWARDS,
            )
        };
        // SAFETY: what the search found is ours to release.
        Some(unsafe { CFRetained::from_raw(found?) })
    }

    /// The number of the physical disk it is a part of, which no other entry has until the system
    /// starts anew. All partitions of a disk have the same, and so do the volumes in the APFS
    /// containers on them, whose names say a disk of their own.
    pub(crate) fn disk(self) -> Option<u64> {
        let mut entry = self;
        let mut disk = None;
        for _ in 0..MOST_ABOVE {
            // The topmost is the disk itself.
            if entry.is_media() {
                disk = entry.number();
            }
            let Some(above) = entry.above() else {
                break;
            };
            entry = above;
        }
        disk
    }

    /// Whether it is a disk, a part of one or a volume.
    fn is_media(&self) -> bool {
        // SAFETY: a live entry, and a name that ends in NUL.
        unsafe { IOObjectConformsTo(self.0, c"IOMedia".as_ptr()) != 0 }
    }

    fn number(&self) -> Option<u64> {
        let mut number = 0;
        // SAFETY: a live entry, and a variable of the kind that is written.
        let result = unsafe { IORegistryEntryGetRegistryEntryID(self.0, &raw mut number) };
        (result == 0).then_some(number)
    }

    /// What it is served by; the first of them, when that is several.
    fn above(&self) -> Option<Device> {
        let mut above = 0;
        // SAFETY: a live entry, a plane that ends in NUL, and a variable of the kind that is written:
        // an entry that is ours to release.
        let result =
            unsafe { IORegistryEntryGetParentEntry(self.0, SERVICES.as_ptr(), &raw mut above) };
        (result == 0 && above != 0).then_some(Device(above))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the entry is ours, and nothing uses it any more.
        let _ = unsafe { IOObjectRelease(self.0) };
    }
}

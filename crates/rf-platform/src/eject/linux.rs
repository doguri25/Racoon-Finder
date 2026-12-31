//! Taking out disks on Linux, through `UDisks2` on the system's bus, as the file managers there do.
//!
//! What is asked in the listing of the drives is read from `/sys` alone ([`ejects`]): the bus is only
//! asked once the user takes a disk out. `UDisks2` may ask the user for a password then (`polkit`), in
//! a window of the desktop's own; the thread that asks waits for it, as long as [`DEADLINE`].
//!
//! A volume leaves the table of the mounts at once when it is unmounted, and what waits to be written
//! is written after that: a slow stick takes minutes for what the copy of a large file has left. So the
//! disk itself is watched while a step has no answer, and one that says nothing any more is not said to
//! have gone ([`EjectError::Unfinished`]).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zbus::connection::{Builder, Connection};
use zbus::fdo::ManagedObjects;
use zbus::zvariant::{DynamicDeserialize, OwnedValue, Value};

pub(super) use super::is_on_its_own as is_mounted;

use super::signals::{Answer, is_taken_away_by_sys, udisks_answer};
use super::{EjectError, Ejected, PATIENCE, patiently};
use crate::bus::{self, Service, call, followed, within};
use crate::disk::{DiskId, disk_folder};
use crate::mount::all_mounted;

/// How long one step may have no answer while the disk does nothing: for the user to give the
/// password, or for a disk that has trouble. As long as it reads or writes the step goes on.
const DEADLINE: Duration = Duration::from_secs(120);

/// The service, asked for all that it knows. The bus starts it when it does not run yet.
const UDISKS: Service<'static> = Service {
    name: "org.freedesktop.UDisks2",
    path: "/org/freedesktop/UDisks2",
    interface: "org.freedesktop.DBus.ObjectManager",
};
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

/// See [`super::ejects`]. The volumes of a disk that holds the system's own stay.
pub(crate) fn ejects(local: &Path) -> Option<DiskId> {
    let disk = disk_under(volume_folder(local)?)?;
    if !is_taken_away_by_sys(&disk) {
        return None;
    }
    let system = volume_folder(Path::new("/"));
    let is_system = system.is_some_and(|volume| disks_under(volume).contains(&disk));
    let name = disk.file_name()?.to_string_lossy().into_owned();
    (!is_system).then(|| DiskId::new(name))
}

/// What the kernel has below `/sys` on the disk of the volume that `local` is on.
fn volume_folder(local: &Path) -> Option<PathBuf> {
    let (device, source) = crate::mount::source_of(local).ok()?;
    disk_folder(device, source.as_deref())
}

/// The disk that the user takes away with the block device `folder`: itself, or the one that an
/// encrypted volume is on. `None` for a device that is made of others in another way (LVM, RAID): those
/// have to be stopped before a disk of theirs goes, which is not done here.
fn disk_under(mut folder: PathBuf) -> Option<PathBuf> {
    // One in another, in another: as deep as nobody makes them, so that this ends.
    for _ in 0..8 {
        let made_of = made_of(&folder);
        if made_of.is_empty() {
            return Some(folder);
        }
        let kind = fs::read_to_string(folder.join("dm/uuid")).ok()?;
        let [below] = <[PathBuf; 1]>::try_from(made_of).ok()?;
        if !kind.starts_with("CRYPT-") {
            return None;
        }
        folder = below;
    }
    None
}

/// All the disks that the block device `folder` is on, in whatever way.
fn disks_under(folder: PathBuf) -> Vec<PathBuf> {
    let mut disks = Vec::new();
    let mut open = vec![(folder, 0)];
    while let Some((folder, depth)) = open.pop() {
        let made_of = made_of(&folder);
        if made_of.is_empty() || depth == 8 {
            disks.push(folder);
        } else {
            open.extend(made_of.into_iter().map(|below| (below, depth + 1)));
        }
    }
    disks
}

/// The folders of the disks that the device-mapper or RAID device `folder` is made of; empty for a disk.
fn made_of(folder: &Path) -> Vec<PathBuf> {
    let Ok(below) = fs::read_dir(folder.join("slaves")) else {
        return Vec::new();
    };
    below
        .filter_map(|below| fs::canonicalize(below.ok()?.path()).ok())
        .filter_map(|below| {
            if below.join("partition").exists() {
                below.parent().map(Path::to_path_buf)
            } else {
                Some(below)
            }
        })
        .collect()
}

/// See [`super::all_of`].
pub(super) fn all_of(roots: &[&Path]) -> Vec<PathBuf> {
    // Where a volume was mounted, there may be a folder of the system's disk by now.
    let mut goes = roots
        .iter()
        .filter(|root| is_mounted(root) && ejects(root).is_some());
    let disk = goes.find_map(|root| disk_under(volume_folder(root)?));
    disk.map(|disk| mounted_from(&disk)).unwrap_or_default()
}

/// Where the volumes of `disk` are mounted.
fn mounted_from(disk: &Path) -> Vec<PathBuf> {
    let mounts = all_mounted().into_iter();
    let on_it = mounts.filter(|mount| {
        let device = rustix::fs::makedev(mount.device.0, mount.device.1);
        let volume = disk_folder(device, Some(&mount.source));
        volume
            .and_then(disk_under)
            .is_some_and(|under| under == disk)
    });
    on_it.map(|mount| mount.at).collect()
}

pub(super) fn eject(roots: &[&Path]) -> Result<Ejected, EjectError> {
    let mounted: Vec<PathBuf> = roots
        .iter()
        .filter(|root| is_mounted(root))
        .map(|root| root.to_path_buf())
        .collect();
    if mounted.is_empty() {
        return Err(EjectError::Other(io::ErrorKind::NotFound.into()));
    }
    // Whoever calls this got the volumes from the list of the drives. A wrong one must not take out the
    // disk of the system.
    if mounted.iter().any(|root| ejects(root).is_none()) {
        return Err(EjectError::Other(io::ErrorKind::Unsupported.into()));
    }
    let disk = volume_folder(&mounted[0]).and_then(disk_under);
    let waits = Waits {
        busy: PATIENCE,
        still: DEADLINE,
        done: &|| requests_in(&fs::read_to_string(disk.as_ref()?.join("stat")).ok()?),
        is_mounted: &is_mounted,
    };
    take_out(Builder::system, &mounted, &waits)?;
    // It is a disk of the user's own, which hangs on a cable or is out of its drive now.
    Ok(Ejected::Free)
}

/// How long the steps are waited for, and what tells how far one is.
struct Waits<'a> {
    /// For what is in use.
    busy: Duration,
    /// For an answer while the disk does nothing.
    still: Duration,
    /// How many requests the disk has done until now.
    done: &'a dyn Fn() -> Option<u64>,
    is_mounted: &'a dyn Fn(&Path) -> bool,
}

/// How many requests a disk has done, by what the kernel keeps in its `stat`: reads, writes, discards
/// and flushes, of which an older kernel does not count the last ones.
fn requests_in(stat: &str) -> Option<u64> {
    let numbers: Vec<u64> = stat
        .split_whitespace()
        .map_while(|n| n.parse().ok())
        .collect();
    let done = [0, 4, 11, 15].iter().filter_map(|&at| numbers.get(at));
    (numbers.len() > 4).then(|| done.sum())
}

/// Takes out the drive whose volumes are mounted at `roots`, through the `UDisks2` of `bus`.
fn take_out(
    bus: impl FnOnce() -> zbus::Result<Builder<'static>> + Send + 'static,
    roots: &[PathBuf],
    waits: &Waits<'_>,
) -> Result<(), EjectError> {
    let (bus, objects) = within(bus::GIVE_UP, move || zbus::block_on(known(bus())))
        .unwrap_or_else(|| Err(EjectError::Other(io::ErrorKind::TimedOut.into())))?;
    let plan =
        plan(&objects, roots).ok_or_else(|| EjectError::Other(io::ErrorKind::NotFound.into()))?;
    let mut unmounted = Vec::new();
    let done = follow(&bus, &plan, waits, &mut unmounted);
    match done {
        Ok(()) | Err(EjectError::Unfinished) => {}
        // The user finds the disk as it was, and can try again. What somebody has mounted elsewhere is
        // not: `UDisks2` would put it where the user's are. An encrypted volume that is locked already
        // stays so: only its password opens it.
        Err(_) => {
            for (path, _) in unmounted.iter().rev().filter(|(_, at)| is_of_the_user(at)) {
                mount_again(&bus, path);
            }
        }
    }
    done
}

/// Does what the `plan` says, up to what fails, and notes the volumes that went in `unmounted`.
fn follow<'a>(
    bus: &Connection,
    plan: &'a Plan,
    waits: &Waits<'_>,
    unmounted: &mut Vec<&'a (String, PathBuf)>,
) -> Result<(), EjectError> {
    for volume in &plan.mounted {
        let (path, at) = volume;
        step(bus, waits, (path, FILESYSTEM, "Unmount"), Some(at))?;
        unmounted.push(volume);
    }
    for path in &plan.unlocked {
        step(bus, waits, (path, ENCRYPTED, "Lock"), None)?;
    }
    plan.last.map_or(Ok(()), |method| {
        step(bus, waits, (&plan.drive, DRIVE, method), None)
    })
}

/// Has the volume at `path` mounted as the system does it. Whether that works is not told: the disk is
/// listed again when it did. Nobody is asked for a password, who has not asked for this.
fn mount_again(bus: &Connection, path: &str) {
    let (bus, path) = (bus.clone(), path.to_owned());
    let mount = move || {
        let silent = HashMap::from([("auth.no_user_interaction", Value::from(true))]);
        zbus::block_on(tell::<String>(&bus, &path, FILESYSTEM, "Mount", silent)).is_ok()
    };
    let _ = within(bus::GIVE_UP, mount);
}

/// Has `UDisks2` do one step: with an object, by one of its interfaces, a method of that. `at` is where
/// the volume is mounted that it unmounts.
fn step(
    bus: &Connection,
    waits: &Waits<'_>,
    (path, interface, method): (&str, &'static str, &'static str),
    at: Option<&Path>,
) -> Result<(), EjectError> {
    let mut before = (waits.done)();
    let mut moved = || {
        let now = (waits.done)();
        std::mem::replace(&mut before, now) != now
    };
    patiently(waits.busy, || {
        let (bus, path) = (bus.clone(), path.to_owned());
        let asked = move || ask(&bus, &path, interface, method);
        let answer = followed(waits.still, asked, &mut moved)
            .unwrap_or_else(|| Err(EjectError::Other(io::ErrorKind::TimedOut.into())));
        match answer {
            // A volume that is still in its folder has not begun to go.
            Err(EjectError::Other(error))
                if error.kind() == io::ErrorKind::TimedOut
                    && !at.is_some_and(|at| (waits.is_mounted)(at)) =>
            {
                Err(EjectError::Unfinished)
            }
            answer => answer,
        }
    })
}

/// A connection to `bus`, and what `UDisks2` knows of on it.
async fn known(
    bus: zbus::Result<Builder<'static>>,
) -> Result<(Connection, ManagedObjects), EjectError> {
    // Without a bus there is no `UDisks2` either.
    let no_bus = |error: zbus::Error| {
        EjectError::Other(io::Error::new(
            io::ErrorKind::Unsupported,
            error.to_string(),
        ))
    };
    let bus = bus::connect(bus, None).await.map_err(no_bus)?;
    let objects = call(&bus, &UDISKS, UDISKS.interface, "GetManagedObjects", &()).await;
    Ok((bus, objects.map_err(|error| refusal(&error))?))
}

/// Has `UDisks2` do `method` with the object at `path`, with no wish of how.
fn ask(bus: &Connection, path: &str, interface: &str, method: &str) -> Result<(), EjectError> {
    match zbus::block_on(tell(bus, path, interface, method, HashMap::new())) {
        Ok(()) => Ok(()),
        Err(error) => match answered(&error) {
            Answer::Gone => Ok(()),
            _ => Err(refusal(&error)),
        },
    }
}

/// What `UDisks2` answers to `method` for the object at `path`, with these `options`.
async fn tell<T>(
    bus: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    options: HashMap<&str, Value<'_>>,
) -> zbus::Result<T>
where
    T: for<'d> DynamicDeserialize<'d>,
{
    let object = Service {
        name: UDISKS.name,
        path,
        interface,
    };
    call(bus, &object, interface, method, &(options,)).await
}

/// Whether the system has mounted the volume at `at` for the user, as it does with a disk that is
/// plugged in.
fn is_of_the_user(at: &Path) -> bool {
    at.starts_with("/media") || at.starts_with("/run/media")
}

/// What `error` says of the disk.
fn answered(error: &zbus::Error) -> Answer {
    match error {
        zbus::Error::MethodError(name, text, _) => {
            udisks_answer(name.as_str(), text.as_deref().unwrap_or_default())
        }
        // The time for a call was over, or the bus is gone.
        zbus::Error::InputOutput(error) => Answer::Refused(error.kind()),
        _ => Answer::Refused(io::ErrorKind::Other),
    }
}

fn refusal(error: &zbus::Error) -> EjectError {
    match answered(error) {
        Answer::InUse(by) => EjectError::InUse { by },
        Answer::Refused(kind) => EjectError::Other(io::Error::new(kind, error.to_string())),
        Answer::Gone => {
            EjectError::Other(io::Error::new(io::ErrorKind::NotFound, error.to_string()))
        }
    }
}

/// What is to be done for a drive to go, by the paths of the objects of `UDisks2`.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    drive: String,
    /// The mounted volumes, and where: one that is mounted twice twice.
    mounted: Vec<(String, PathBuf)>,
    /// The encrypted volumes that are open.
    unlocked: Vec<String>,
    /// The drive's own method that ends it; `None` for one that is only to be unmounted, as a memory
    /// card in a slot that cannot be turned off.
    last: Option<&'static str>,
}

/// A block device as `UDisks2` knows it: a disk, a partition or an opened encrypted volume.
struct Block<'a> {
    path: &'a str,
    drive: Option<&'a str>,
    /// The encrypted volume that this is the content of.
    content_of: Option<&'a str>,
    mounts: Vec<PathBuf>,
}

type Properties = HashMap<String, OwnedValue>;

/// What to do for the drive of the volumes at `roots`; `None` when `UDisks2` knows of none.
fn plan(objects: &ManagedObjects, roots: &[PathBuf]) -> Option<Plan> {
    let blocks: Vec<Block<'_>> = objects
        .iter()
        .filter_map(|(path, interfaces)| {
            let block = interfaces.get(BLOCK)?;
            Some(Block {
                path: path.as_str(),
                drive: object_in(block, "Drive"),
                content_of: object_in(block, "CryptoBackingDevice"),
                mounts: interfaces
                    .get(FILESYSTEM)
                    .map(mounts_in)
                    .unwrap_or_default(),
            })
        })
        .collect();
    let is_listed = |block: &Block<'_>| block.mounts.iter().any(|mount| roots.contains(mount));
    let drive = drive_of(&blocks, blocks.iter().find(|block| is_listed(block))?).0?;

    let mut mounted = Vec::new();
    let mut unlocked = Vec::new();
    for block in &blocks {
        let (on, depth) = drive_of(&blocks, block);
        if on == Some(drive) {
            let mounts = block.mounts.iter();
            mounted.extend(mounts.map(|mount| (!is_of_the_user(mount), block.path, mount)));
            unlocked.extend(block.content_of.map(|volume| (depth, volume)));
        }
    }
    // What is not mounted again (`take_out`) comes last: one before it that is in use keeps it.
    mounted.sort_unstable();
    // Of an encrypted volume in another, the inner one.
    unlocked.sort_unstable_by(|one, other| other.cmp(one));
    let mounted = mounted.into_iter();
    let unlocked = unlocked.into_iter();
    Some(Plan {
        drive: drive.to_owned(),
        mounted: mounted
            .map(|(_, path, at)| (path.to_owned(), at.clone()))
            .collect(),
        unlocked: unlocked.map(|(_, path)| path.to_owned()).collect(),
        last: last_step(objects, &blocks, drive),
    })
}

/// The drive that `block` is on, and how many encrypted volumes it is in.
fn drive_of<'a>(blocks: &[Block<'a>], block: &Block<'a>) -> (Option<&'a str>, usize) {
    let (mut drive, mut content_of) = (block.drive, block.content_of);
    let mut depth = 0;
    while let Some(volume) = content_of
        && depth < blocks.len()
    {
        let around = blocks.iter().find(|block| block.path == volume);
        drive = around.and_then(|around| around.drive);
        content_of = around.and_then(|around| around.content_of);
        depth += 1;
    }
    (drive, depth)
}

/// The method that ends `drive`. One that shares its box with another whose volumes are mounted is not
/// turned off: the other would go with it.
fn last_step(objects: &ManagedObjects, blocks: &[Block<'_>], drive: &str) -> Option<&'static str> {
    let drives = || {
        objects
            .iter()
            .filter_map(|(path, interfaces)| Some((path.as_str(), interfaces.get(DRIVE)?)))
    };
    let (_, own) = drives().find(|&(path, _)| path == drive)?;
    let is = |name: &str| {
        own.get(name)
            .and_then(|value| value.downcast_ref::<bool>().ok())
            .unwrap_or(false)
    };
    let group = |of: &Properties| {
        let group = of.get("SiblingId")?.downcast_ref::<String>().ok()?;
        (!group.is_empty()).then_some(group)
    };
    let is_mounted = |drive: &str| {
        blocks
            .iter()
            .any(|block| !block.mounts.is_empty() && drive_of(blocks, block).0 == Some(drive))
    };
    let shares = || {
        group(own).is_some_and(|own| {
            drives().any(|(path, other)| {
                path != drive && group(other).as_ref() == Some(&own) && is_mounted(path)
            })
        })
    };
    if is("Ejectable") {
        Some("Eject")
    } else if is("CanPowerOff") && !shares() {
        Some("PowerOff")
    } else {
        None
    }
}

/// The object that the property `name` names; `/` stands for none.
fn object_in<'a>(properties: &'a Properties, name: &str) -> Option<&'a str> {
    match &**properties.get(name)? {
        Value::ObjectPath(path) if path.as_str() != "/" => Some(path.as_str()),
        _ => None,
    }
}

/// Where a file system is mounted: its paths are bytes with a NUL at the end.
fn mounts_in(filesystem: &Properties) -> Vec<PathBuf> {
    let mounts = filesystem.get("MountPoints");
    let mounts = mounts.and_then(|mounts| mounts.try_clone().ok());
    let mounts = mounts.and_then(|mounts| Vec::<Vec<u8>>::try_from(mounts).ok());
    let path = |bytes: Vec<u8>| {
        let end = bytes.iter().position(|&byte| byte == 0);
        PathBuf::from(OsStr::from_bytes(&bytes[..end.unwrap_or(bytes.len())]))
    };
    mounts.unwrap_or_default().into_iter().map(path).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Instant;

    use zbus::fdo::ObjectManager;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath};

    use super::*;
    use crate::bus::private::{LONG, PrivateBus};

    const STICK: &str = "/media/me/STICK";
    const SAFE: &str = "/media/me/SAFE";

    /// The path of the block device or the drive `name`.
    fn at(name: &str) -> String {
        let kind = if name.starts_with("drive") {
            "drives"
        } else {
            "block_devices"
        };
        format!("{}/{kind}/{name}", UDISKS.path)
    }

    /// The property that names the object `name`; none for an empty one.
    fn object(name: &str) -> OwnedObjectPath {
        let path = if name.is_empty() {
            "/".to_owned()
        } else {
            at(name)
        };
        OwnedObjectPath::try_from(path).unwrap()
    }

    /// Paths as `UDisks2` gives them.
    fn bytes(paths: &[&str]) -> Vec<Vec<u8>> {
        let ended = |path: &&str| [path.as_bytes(), b"\0"].concat();
        paths.iter().map(ended).collect()
    }

    /// What `UDisks2` knows of a machine.
    #[derive(Default)]
    struct Known(ManagedObjects);

    impl Known {
        fn put(&mut self, name: &str, interface: &'static str, properties: &[(&str, Value<'_>)]) {
            let properties = properties
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.try_to_owned().unwrap()));
            self.0
                .entry(object(name))
                .or_default()
                .insert(interface.try_into().unwrap(), properties.collect());
        }

        fn drive(mut self, name: &str, group: &str, ejectable: bool, can_power_off: bool) -> Known {
            let properties = [
                ("SiblingId", Value::from(group)),
                ("Ejectable", Value::from(ejectable)),
                ("CanPowerOff", Value::from(can_power_off)),
            ];
            self.put(name, DRIVE, &properties);
            self
        }

        /// The block device `name` on `drive`, or in the encrypted volume `content_of`.
        fn block(mut self, name: &str, drive: &str, content_of: &str, mounts: &[&str]) -> Known {
            let path = |name| Value::from(ObjectPath::from(object(name)));
            let properties = [
                ("Drive", path(drive)),
                ("CryptoBackingDevice", path(content_of)),
            ];
            self.put(name, BLOCK, &properties);
            if !mounts.is_empty() {
                let mounts = [("MountPoints", Value::from(bytes(mounts)))];
                self.put(name, FILESYSTEM, &mounts);
            }
            self
        }

        fn plan(&self, roots: &[&str]) -> Option<Plan> {
            let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
            plan(&self.0, &roots)
        }
    }

    fn planned(mounted: &[(&str, &str)], unlocked: &[&str], last: Option<&'static str>) -> Plan {
        let mounted = mounted.iter();
        Plan {
            drive: at("drive_stick"),
            mounted: mounted.map(|(name, on)| (at(name), on.into())).collect(),
            unlocked: unlocked.iter().map(|name| at(name)).collect(),
            last,
        }
    }

    #[test]
    fn a_drive_goes_with_all_that_is_mounted_of_it() {
        let known = Known::default()
            .drive("drive_system", "", false, false)
            .block("sda1", "drive_system", "", &["/", "/home"])
            .drive("drive_stick", "", true, true)
            .block("sdb", "drive_stick", "", &[])
            .block("sdb1", "drive_stick", "", &[STICK])
            .block("sdb2", "drive_stick", "", &["/media/me/B", "/srv/b"])
            .block("sdb3", "drive_stick", "", &[])
            .block("loop0", "", "", &["/media/me/image"]);
        let (stick, b, srv) = (("sdb1", STICK), ("sdb2", "/media/me/B"), ("sdb2", "/srv/b"));
        let all = planned(&[stick, b, srv], &[], Some("Eject"));
        assert_eq!(known.plan(&[STICK, "/media/me/B"]).as_ref(), Some(&all));
        // The one volume names the drive as well as all of them.
        assert_eq!(known.plan(&[STICK]), Some(all));
        // A mounted image is on no drive, and of a share nothing is known.
        assert_eq!(known.plan(&["/media/me/image"]), None);
        assert_eq!(known.plan(&["/media/me/share"]), None);
        assert_eq!(Known::default().plan(&[STICK]), None);
    }

    /// Whichever is in use, what went before it can be put back.
    #[test]
    fn what_is_not_mounted_again_goes_last() {
        let known = Known::default()
            .drive("drive_stick", "", true, true)
            .block("sdb1", "drive_stick", "", &["/mnt/a"])
            .block("sdb2", "drive_stick", "", &["/media/me/B"])
            .block("sdb3", "drive_stick", "", &["/srv/c"])
            .block("sdb4", "drive_stick", "", &["/run/media/me/D"]);
        let order = [
            ("sdb2", "/media/me/B"),
            ("sdb4", "/run/media/me/D"),
            ("sdb1", "/mnt/a"),
            ("sdb3", "/srv/c"),
        ];
        let plan = planned(&order, &[], Some("Eject"));
        // The app asks with all of them, wherever they are mounted.
        let roots = order.map(|(_, at)| at);
        assert_eq!(known.plan(&roots), Some(plan));
    }

    #[test]
    fn an_encrypted_volume_is_locked_once_what_is_in_it_is_not_mounted() {
        let known = Known::default()
            .drive("drive_stick", "", false, true)
            .block("sdb", "drive_stick", "", &[])
            .block("sdb1", "drive_stick", "", &[STICK])
            .block("sdb2", "drive_stick", "", &[])
            .block("dm_2d0", "", "sdb2", &[SAFE])
            // One that is open and not mounted, and one in another.
            .block("sdb3", "drive_stick", "", &[])
            .block("dm_2d1", "", "sdb3", &[])
            .block("dm_2d2", "", "dm_2d1", &[])
            .block("sdb4", "drive_stick", "", &[]);
        let plan = known.plan(&[SAFE, STICK]).unwrap();
        assert_eq!(plan.drive, at("drive_stick"));
        let mounted = [(at("dm_2d0"), SAFE.into()), (at("sdb1"), STICK.into())];
        assert_eq!(plan.mounted, mounted);
        assert_eq!(plan.unlocked, [at("dm_2d1"), at("sdb3"), at("sdb2")]);
        assert_eq!(plan.last, Some("PowerOff"));
        // The one volume names the drive as well as the other.
        assert_eq!(known.plan(&[SAFE]).unwrap().drive, plan.drive);
    }

    #[test]
    fn a_drive_ends_as_it_can() {
        for (ejectable, can_power_off, last) in [
            (true, true, Some("Eject")),
            (true, false, Some("Eject")),
            (false, true, Some("PowerOff")),
            (false, false, None),
        ] {
            let known = Known::default()
                .drive("drive_stick", "usb-1", ejectable, can_power_off)
                .block("sdb1", "drive_stick", "", &[STICK]);
            let plan = known.plan(&[STICK]).unwrap();
            assert_eq!(plan, planned(&[("sdb1", STICK)], &[], last));
        }
        // Two disks in a dock: the one in use would lose its power with the other.
        for (group, mounts, last) in [
            ("dock", &["/media/me/OTHER"][..], None),
            ("dock", &[], Some("PowerOff")),
            ("another", &["/media/me/OTHER"], Some("PowerOff")),
        ] {
            let known = Known::default()
                .drive("drive_stick", "dock", false, true)
                .block("sdb1", "drive_stick", "", &[STICK])
                .drive("drive_other", group, false, true)
                .block("sdc1", "drive_other", "", mounts);
            assert_eq!(known.plan(&[STICK]).unwrap().last, last, "{group}");
        }
    }

    #[test]
    fn the_disk_under_an_encrypted_volume_is_the_one_to_take_out() {
        let sys = tempfile::tempdir().unwrap();
        let sys = sys.path().canonicalize().unwrap();
        let device = |at: &str, kind: &str, made_of: &[&str]| {
            let folder = sys.join(at);
            fs::create_dir_all(folder.join("slaves")).unwrap();
            if !kind.is_empty() {
                fs::create_dir(folder.join("dm")).unwrap();
                fs::write(folder.join("dm/uuid"), kind).unwrap();
            }
            for below in made_of {
                let name = Path::new(below).file_name().unwrap();
                symlink(sys.join(below), folder.join("slaves").join(name)).unwrap();
            }
            folder
        };
        let disk = device("usb2/block/sdb", "", &[]);
        let part = sys.join("usb2/block/sdb/sdb2");
        fs::create_dir(&part).unwrap();
        fs::write(part.join("partition"), "2\n").unwrap();
        let other = device("ata1/block/sda", "", &[]);
        assert_eq!(disk_under(disk.clone()), Some(disk.clone()));
        let part = "usb2/block/sdb/sdb2";
        let open = device("virtual/dm-0", "CRYPT-LUKS2-0123-luks\n", &[part]);
        assert_eq!(disk_under(open), Some(disk.clone()));
        // LVM in it, or over two disks: more than the disk is to be stopped.
        let inner = device("virtual/dm-1", "LVM-0123\n", &["virtual/dm-0"]);
        assert_eq!(disk_under(inner.clone()), None);
        let both = device("virtual/dm-2", "LVM-0123\n", &[part, "ata1/block/sda"]);
        assert_eq!(disk_under(both.clone()), None);
        let raid = device("virtual/md0", "", &["ata1/block/sda", part]);
        assert_eq!(disk_under(raid), None);
        // Which disks the system is on is known all the same.
        assert_eq!(disks_under(inner), [disk.as_path()]);
        let mut disks = disks_under(both);
        disks.sort();
        assert_eq!(disks, [other, disk]);
    }

    #[test]
    fn the_disk_of_the_system_and_what_is_on_none_stay() {
        for path in ["/", "/proc", "/dev/shm", "/none/such"] {
            assert_eq!(ejects(Path::new(path)), None, "{path}");
        }
        let gone = eject(&[Path::new("/none/such")]);
        assert!(
            matches!(&gone, Err(EjectError::Other(error)) if error.kind() == io::ErrorKind::NotFound),
            "{gone:?}"
        );
    }

    #[test]
    fn where_no_bus_is_no_disk_goes() {
        let dir = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", dir.path().join("none").display());
        let bus = move || Builder::address(address.as_str());
        let answer = take_out(bus, &[STICK.into()], &waiting(Duration::ZERO));
        assert_eq!(kind_of(&answer), Some(io::ErrorKind::Unsupported));
    }

    #[test]
    fn what_a_disk_has_done_is_read() {
        let stat = " 100 5 2272 15 40 3 26476 11 1 11435 28650 7 0 24066 167 2 0\n";
        assert_eq!(requests_in(stat), Some(100 + 40 + 7 + 2));
        // As kernels before 4.18 write it, and one that says nothing.
        assert_eq!(
            requests_in("100 5 2272 15 40 3 26476 11 0 11435 28650\n"),
            Some(140)
        );
        assert_eq!(requests_in(""), None);
        assert_eq!(requests_in("none"), None);
    }

    #[test]
    fn all_that_goes_with_a_disk_is_found() {
        let system = Path::new("/");
        // The system may be on several disks, or in a container on none.
        if let Some(disk) = volume_folder(system).and_then(disk_under) {
            let all = mounted_from(&disk);
            assert!(all.contains(&system.to_path_buf()), "{all:?}");
            assert!(!all.contains(&PathBuf::from("/proc")), "{all:?}");
        }
        // It stays, and so does what is at a folder that is no volume's any more.
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(all_of(&[system, folder.path()]), Vec::<PathBuf>::new());
    }

    /// Waits for what is in use as long as `busy`, for a disk that has nothing to do and whose volumes
    /// go at once.
    fn waiting(busy: Duration) -> Waits<'static> {
        Waits {
            busy,
            still: LONG,
            done: &|| Some(0),
            is_mounted: &|_| false,
        }
    }

    /// The kind of an error that is not that of a disk in use.
    fn kind_of(answer: &Result<(), EjectError>) -> Option<io::ErrorKind> {
        match answer {
            Err(EjectError::Other(error)) => Some(error.kind()),
            _ => None,
        }
    }

    /// The errors of `UDisks2` that are played here.
    #[derive(Clone, Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.UDisks2.Error")]
    enum Refused {
        #[zbus(error)]
        Bus(zbus::Error),
        Failed(String),
        NotAuthorizedDismissed(String),
        NotMounted(String),
        DeviceBusy(String),
        Timedout(String),
    }

    /// What was asked of the machine, and what it refuses.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Asked>>);

    #[derive(Default)]
    struct Asked {
        done: Vec<String>,
        /// What does not answer before what holds it is dropped.
        held: Option<(&'static str, mpsc::Receiver<()>)>,
        /// As often as the number says.
        refused: Vec<(&'static str, Refused, usize)>,
    }

    impl Log {
        /// The app asks for everything without options.
        fn ask(&self, what: String, options: Options) -> Result<(), Refused> {
            assert_eq!(options.into_keys().next(), None);
            let held = {
                let held = &mut self.0.lock().unwrap().held;
                held.take_if(|(held, _)| *held == what)
            };
            if let Some((_, held)) = held {
                let _ = held.recv_timeout(LONG);
            }
            let mut log = self.0.lock().unwrap();
            let refused = log.refused.iter_mut();
            let answer = refused
                .filter(|(refused, _, times)| *refused == what && *times > 0)
                .map(|(_, error, times)| {
                    *times -= 1;
                    Err(error.clone())
                })
                .next()
                .unwrap_or(Ok(()));
            log.done.push(what);
            answer
        }

        fn refuse(&self, what: &'static str, error: Refused, times: usize) {
            let mut log = self.0.lock().unwrap();
            log.refused.push((what, error, times));
        }

        /// Has the next `what` answer once what this gives is dropped.
        fn hold(&self, what: &'static str) -> mpsc::Sender<()> {
            let (free, held) = mpsc::channel();
            self.0.lock().unwrap().held = Some((what, held));
            free
        }

        /// What was asked since this was called last.
        fn asked(&self) -> Vec<String> {
            let mut log = self.0.lock().unwrap();
            log.refused.clear();
            std::mem::take(&mut log.done)
        }
    }

    type Options = HashMap<String, OwnedValue>;

    struct FakeBlock {
        drive: &'static str,
        content_of: &'static str,
    }

    #[zbus::interface(name = "org.freedesktop.UDisks2.Block")]
    impl FakeBlock {
        #[zbus(property)]
        fn drive(&self) -> OwnedObjectPath {
            object(self.drive)
        }

        #[zbus(property)]
        fn crypto_backing_device(&self) -> OwnedObjectPath {
            object(self.content_of)
        }
    }

    struct FakeFilesystem(&'static str, &'static str, Log);

    #[zbus::interface(name = "org.freedesktop.UDisks2.Filesystem")]
    impl FakeFilesystem {
        #[zbus(property)]
        fn mount_points(&self) -> Vec<Vec<u8>> {
            bytes(&[self.1])
        }

        fn unmount(&self, options: Options) -> Result<(), Refused> {
            self.2.ask(format!("unmount {}", self.0), options)
        }

        /// Nobody is to be asked for a password then, who has not asked for this.
        fn mount(&self, mut options: Options) -> Result<String, Refused> {
            let silent = options.remove("auth.no_user_interaction").unwrap();
            assert!(bool::try_from(silent).unwrap());
            self.2.ask(format!("mount {}", self.0), options)?;
            Ok(self.1.to_owned())
        }
    }

    struct FakeEncrypted(&'static str, Log);

    #[zbus::interface(name = "org.freedesktop.UDisks2.Encrypted")]
    impl FakeEncrypted {
        fn lock(&self, options: Options) -> Result<(), Refused> {
            self.1.ask(format!("lock {}", self.0), options)
        }
    }

    struct FakeDrive {
        ejectable: bool,
        can_power_off: bool,
        sibling_id: &'static str,
        log: Log,
    }

    #[zbus::interface(name = "org.freedesktop.UDisks2.Drive")]
    impl FakeDrive {
        #[zbus(property)]
        fn ejectable(&self) -> bool {
            self.ejectable
        }

        #[zbus(property)]
        fn can_power_off(&self) -> bool {
            self.can_power_off
        }

        #[zbus(property)]
        fn sibling_id(&self) -> &'static str {
            self.sibling_id
        }

        fn eject(&self, options: Options) -> Result<(), Refused> {
            self.log.ask("eject".to_owned(), options)
        }

        fn power_off(&self, options: Options) -> Result<(), Refused> {
            self.log.ask("power off".to_owned(), options)
        }
    }

    /// Plays `UDisks2` with a stick that has an open volume and an encrypted one.
    fn play(bus: &PrivateBus, ejectable: bool, log: &Log) -> Connection {
        let drive = FakeDrive {
            ejectable,
            can_power_off: true,
            sibling_id: "",
            log: log.clone(),
        };
        let log = log.clone();
        bus.host(UDISKS.name, move |host| {
            let block = |drive, content_of| FakeBlock { drive, content_of };
            let mounted = |name, at| FakeFilesystem(name, at, log.clone());
            host.serve_at(UDISKS.path, ObjectManager)?
                .serve_at(at("drive_stick"), drive)?
                .serve_at(at("sdb1"), block("drive_stick", ""))?
                .serve_at(at("sdb1"), mounted("sdb1", STICK))?
                .serve_at(at("sdb2"), block("drive_stick", ""))?
                .serve_at(at("sdb2"), FakeEncrypted("sdb2", log.clone()))?
                .serve_at(at("dm_2d0"), block("", "sdb2"))?
                .serve_at(at("dm_2d0"), mounted("dm-0", SAFE))
        })
    }

    /// Takes the stick out as the app does, on this bus.
    fn take_out_on(bus: &PrivateBus, patience: Duration) -> Result<(), EjectError> {
        take_out_as(bus, &waiting(patience))
    }

    fn take_out_as(bus: &PrivateBus, waits: &Waits<'_>) -> Result<(), EjectError> {
        let address = bus.address();
        let bus = move || Builder::address(address.as_str());
        take_out(bus, &[STICK.into(), SAFE.into()], waits)
    }

    const UNMOUNTED: [&str; 2] = ["unmount dm-0", "unmount sdb1"];

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn a_disk_that_still_writes_is_waited_for() {
        let bus = PrivateBus::start(None);
        let log = Log::default();
        let _udisks = play(&bus, true, &log);
        // It writes for as long as three of the limits, and then it is done.
        let free = Mutex::new(Some(log.hold(UNMOUNTED[0])));
        let written = Mutex::new(0);
        let start = Instant::now();
        let done = || {
            let mut written = written.lock().unwrap();
            *written += 1;
            if start.elapsed() > Duration::from_millis(900) {
                free.lock().unwrap().take();
            }
            Some(*written)
        };
        let waits = Waits {
            still: Duration::from_millis(300),
            done: &done,
            ..waiting(Duration::ZERO)
        };
        take_out_as(&bus, &waits).expect("taken out");
        assert!(start.elapsed() > Duration::from_millis(900));
        let done = [&UNMOUNTED[..], &["lock sdb2", "eject"]].concat();
        assert_eq!(log.asked(), done);
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn a_disk_that_says_nothing_any_more_is_not_said_to_be_free() {
        let bus = PrivateBus::start(None);
        let log = Log::default();
        let _udisks = play(&bus, true, &log);
        let still = Duration::from_millis(300);
        let (mounted, gone) = (|_: &Path| true, |_: &Path| false);
        let waits = |is_mounted| Waits {
            still,
            is_mounted,
            ..waiting(Duration::ZERO)
        };
        // Its folder has gone, and it may still be written to.
        let free = log.hold(UNMOUNTED[0]);
        let answer = take_out_as(&bus, &waits(&gone));
        assert!(matches!(answer, Err(EjectError::Unfinished)), "{answer:?}");
        drop(free);
        // `UDisks2` itself has waited long enough.
        log.asked();
        log.refuse(UNMOUNTED[1], Refused::Timedout("too long".to_owned()), 1);
        let answer = take_out_as(&bus, &waits(&gone));
        assert!(matches!(answer, Err(EjectError::Unfinished)), "{answer:?}");
        // Nobody knows what becomes of a drive that does not answer.
        log.asked();
        let free = log.hold("eject");
        let answer = take_out_as(&bus, &waits(&gone));
        assert!(matches!(answer, Err(EjectError::Unfinished)), "{answer:?}");
        drop(free);
        // The user has not answered: it is there as before.
        log.asked();
        let free = log.hold(UNMOUNTED[0]);
        let answer = take_out_as(&bus, &waits(&mounted));
        assert_eq!(kind_of(&answer), Some(io::ErrorKind::TimedOut));
        drop(free);
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn a_drive_that_stays_is_mounted_again() {
        let bus = PrivateBus::start(None);
        let log = Log::default();
        let _udisks = play(&bus, false, &log);
        let busy = || Refused::DeviceBusy("target is busy".to_owned());
        for (refused, done) in [
            (UNMOUNTED[0], &[UNMOUNTED[0]][..]),
            (UNMOUNTED[1], &[UNMOUNTED[0], UNMOUNTED[1], "mount dm-0"]),
            (
                "lock sdb2",
                &[
                    UNMOUNTED[0],
                    UNMOUNTED[1],
                    "lock sdb2",
                    "mount sdb1",
                    "mount dm-0",
                ],
            ),
        ] {
            log.refuse(refused, busy(), 1);
            let answer = take_out_on(&bus, Duration::ZERO);
            assert!(
                matches!(answer, Err(EjectError::InUse { by: None })),
                "{answer:?}"
            );
            assert_eq!(log.asked(), done);
        }
        // A volume that somebody has mounted elsewhere is not put where the user's are.
        let elsewhere = ("sdb1".to_owned(), PathBuf::from("/srv/b"));
        assert!(!is_of_the_user(&elsewhere.1));
        assert!(is_of_the_user(Path::new(STICK)));
        assert!(is_of_the_user(Path::new("/run/media/me/STICK")));
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn a_drive_is_taken_out_over_a_real_bus() {
        for (ejectable, last) in [(true, "eject"), (false, "power off")] {
            let bus = PrivateBus::start(None);
            let log = Log::default();
            let _udisks = play(&bus, ejectable, &log);
            take_out_on(&bus, Duration::ZERO).expect("taken out");
            let done = [&UNMOUNTED[..], &["lock sdb2", last]].concat();
            assert_eq!(log.asked(), done);
            // One that somebody else unmounts meanwhile does not hold up the others.
            log.refuse(UNMOUNTED[0], Refused::NotMounted("gone".to_owned()), 1);
            take_out_on(&bus, Duration::ZERO).expect("taken out");
            assert_eq!(log.asked(), done);
        }
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn a_drive_in_use_is_waited_for_and_then_stays() {
        let bus = PrivateBus::start(None);
        let log = Log::default();
        let _udisks = play(&bus, true, &log);
        let busy = || Refused::DeviceBusy("target is busy".to_owned());
        // What is only about to be closed.
        log.refuse(UNMOUNTED[1], busy(), 2);
        take_out_on(&bus, LONG).expect("taken out");
        let asked = log.asked();
        let unmounts = asked.iter().filter(|asked| *asked == UNMOUNTED[1]);
        assert_eq!(unmounts.count(), 3, "{asked:?}");

        log.refuse(UNMOUNTED[1], busy(), usize::MAX);
        let start = Instant::now();
        let answer = take_out_on(&bus, Duration::from_millis(300));
        assert!(
            matches!(answer, Err(EjectError::InUse { by: None })),
            "{answer:?}"
        );
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
        let asked = log.asked();
        assert!(!asked.iter().any(|asked| asked == "eject"), "{asked:?}");
        // The program that locks the volume says it in words of its own.
        let failed = || Refused::Failed("Error locking: Device or resource busy".to_owned());
        log.refuse("lock sdb2", failed(), usize::MAX);
        let answer = take_out_on(&bus, Duration::ZERO);
        assert!(
            matches!(answer, Err(EjectError::InUse { by: None })),
            "{answer:?}"
        );
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn what_keeps_a_drive_is_told_over_a_real_bus() {
        let bus = PrivateBus::start(None);
        // A system without `UDisks2`.
        let answer = take_out_on(&bus, LONG);
        assert_eq!(kind_of(&answer), Some(io::ErrorKind::Unsupported));
        let log = Log::default();
        let _udisks = play(&bus, false, &log);
        for (what, error, kind) in [
            (
                UNMOUNTED[0],
                Refused::NotAuthorizedDismissed("the user closed the window".to_owned()),
                io::ErrorKind::PermissionDenied,
            ),
            (
                "power off",
                Refused::Failed("no such switch".to_owned()),
                io::ErrorKind::Other,
            ),
        ] {
            log.refuse(what, error, 1);
            let answer = take_out_on(&bus, LONG);
            assert_eq!(kind_of(&answer), Some(kind), "{answer:?}");
            // It ends there, and what went is mounted again.
            let mut asked = log.asked();
            asked.retain(|asked| !asked.starts_with("mount "));
            assert_eq!(asked.last().map(String::as_str), Some(what));
        }
        // A volume of which it knows nothing.
        let address = bus.address();
        let bus = move || Builder::address(address.as_str());
        let answer = take_out(bus, &["/media/me/NONE".into()], &waiting(Duration::ZERO));
        assert_eq!(kind_of(&answer), Some(io::ErrorKind::NotFound));
        assert_eq!(log.asked(), Vec::<String>::new());
    }
}

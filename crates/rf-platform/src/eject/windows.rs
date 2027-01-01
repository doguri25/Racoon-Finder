#![allow(unsafe_code, reason = "the devices, and the volumes on them, need FFI")]

//! Taking out disks on Windows.
//!
//! A stick or an external disk is a device, and is ejected as by 하드웨어 안전하게 제거: Windows asks all
//! that has something open on it, writes what waits, and takes the device out of the system. A card in
//! a reader and a disc are in a device that stays: their volumes are locked, which nothing that is open
//! on them allows, and dismounted, and the drive lets go of the medium.
//!
//! What goes is a device, or a medium, with all that is on it: two disks in one box, and the volumes
//! that have no letter. The system is asked for those as the disk is taken out, for the list that the
//! user sees may be older ([`going`], [`volumes_on`]).

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use rf_core::VPath;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DRP_CAPABILITIES, CM_DRP_SERVICE, CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_IDW,
    CM_Get_Parent, CM_Request_Device_EjectW, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    HDEVINFO, MAX_DEVICE_ID_LEN, PNP_VETO_TYPE, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{HANDLE, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDriveTypeW,
    GetVolumePathNamesForVolumeNameW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_CHECK_VERIFY,
    IOCTL_STORAGE_EJECT_MEDIA, IOCTL_STORAGE_MEDIA_REMOVAL, IOCTL_STORAGE_QUERY_PROPERTY,
    PREVENT_MEDIA_REMOVAL, PropertyStandardQuery, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};
use windows::core::PCWSTR;

use super::signals::{
    self, Answer, DRIVE_CDROM, DRIVE_REMOTE, DRIVE_REMOVABLE, Described, Number, Step, Way, answer,
    described, is_image, is_still_in, is_taken_away, lock_answer, name_of, step, way,
};
use super::{EjectError, Ejected, PATIENCE, patiently, wait_until_gone};
use crate::disk::{DiskId, Keeper, device_number, keeper_of, open_volume};
use crate::watch::{LetGo, let_go_of};
use crate::win_util::{Quiet, to_io, wide};

/// How long a disk that went, and its letters, may still be there: what is there then has not gone.
const LAST_LOOK: Duration = Duration::from_secs(5);

/// See [`super::ejects`]. The disk that Windows is on stays, on whatever bus it is.
pub(crate) fn ejects(root: &Path) -> Option<DiskId> {
    let _quiet = Quiet::new();
    going(root).map(|going| DiskId::new(name_of(&going.disks)))
}

/// The kind of the drive with the top folder `root` (`GetDriveTypeW`), the number of the disk that it is on,
/// and what that says of itself. A server is asked nothing.
pub(crate) fn what_it_says(root: &Path) -> (u32, Option<Number>, Option<Described>) {
    let _quiet = Quiet::new();
    let kind = kind_of(root);
    let volume = if kind == DRIVE_REMOTE {
        None
    } else {
        volume_of(root).ok()
    };
    let number = volume.as_deref().and_then(number_of);
    let disk = volume.and_then(|volume| description(&volume).ok());
    (kind, number, disk)
}

/// What goes when the disk of a volume is taken out.
struct Going {
    /// The device of that volume.
    volume: PathBuf,
    /// How, and the device that is ejected; `None` when there is no way that is known here.
    way: Option<(Way, Option<u32>)>,
    /// The disks that go.
    disks: Vec<Number>,
    /// Whether it is nothing that the user could take away.
    is_image: bool,
}

/// What goes with the volume that has its top folder at `root`; `None` for what stays: the disk of the
/// system, and one with that in its box.
fn going(root: &Path) -> Option<Going> {
    let kind = kind_of(root);
    // A server is not asked anything.
    if kind == DRIVE_REMOTE {
        return None;
    }
    // This is an error for a letter that stands for a folder (`subst`).
    let volume = volume_of(root).ok()?;
    let disk = description(&volume).ok();
    if !is_taken_away(kind, disk.as_ref()) {
        return None;
    }
    let disk = disk.unwrap_or_else(|| Described {
        removable: kind == DRIVE_REMOVABLE,
        ..Described::default()
    });
    let own = number_of(&volume)?;
    let (device, others) = if kind == DRIVE_CDROM {
        (None, Vec::new())
    } else {
        device_of(own).ok()?
    };
    let way = way(kind, &disk, device.is_some(), !others.is_empty());
    let others: Vec<Number> = others.into_iter().flatten().collect();
    let disks = signals::going(way, own, &others);
    let stays = system_disk().is_some_and(|system| disks.contains(&system));
    (!stays).then(|| Going {
        volume,
        way: way.map(|way| (way, device)),
        disks,
        is_image: is_image(&disk),
    })
}

/// The disk that `volume` is on, or that is opened by its own path.
fn number_of(volume: &Path) -> Option<Number> {
    let number = device_number(volume).ok()?;
    Some((number.DeviceType, number.DeviceNumber))
}

/// What `GetDriveTypeW` says of the drive with the top folder `root`.
fn kind_of(root: &Path) -> u32 {
    let root = wide(root.as_os_str());
    // SAFETY: `root` ends in NUL and outlives the call.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }
}

/// The disk that Windows runs from. `None` for one that has no number of its own, as a volume over
/// several disks.
fn system_disk() -> Option<Number> {
    static SYSTEM: OnceLock<Option<Number>> = OnceLock::new();
    let find = || number_of(&volume_of(Path::new(&std::env::var_os("SystemRoot")?)).ok()?);
    *SYSTEM.get_or_init(find)
}

/// What the disk of `volume` says of itself.
fn description(volume: &Path) -> io::Result<Described> {
    let volume = open_volume(volume)?;
    let asked = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    // The structure and its texts, which are short.
    let mut said = [0_u8; 1024];
    let mut returned = 0_u32;
    // SAFETY: the handle belongs to `volume`, which stays open for the call. `asked` is a query of the
    // size given, `said` a writable buffer of its size, which no structure is read from, and `returned`
    // a writable count, which a call without an `OVERLAPPED` needs.
    unsafe {
        DeviceIoControl(
            HANDLE(volume.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const asked).cast()),
            size_as_u32::<STORAGE_PROPERTY_QUERY>()?,
            Some(said.as_mut_ptr().cast()),
            u32::try_from(said.len()).map_err(io::Error::other)?,
            Some(&raw mut returned),
            None,
        )
    }
    .map_err(|e| to_io(&e))?;
    let said = said.get(..returned as usize).unwrap_or_default();
    described(said).ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
}

fn size_as_u32<T>() -> io::Result<u32> {
    u32::try_from(size_of::<T>()).map_err(io::Error::other)
}

pub(super) fn is_mounted(local: &Path) -> bool {
    let _quiet = Quiet::new();
    local.exists()
}

/// See [`super::all_of`].
pub(super) fn all_of(roots: &[&Path]) -> Vec<PathBuf> {
    let _quiet = Quiet::new();
    let going = roots.iter().find_map(|root| going(root));
    let volumes = going.map(|going| volumes_on(&going.disks));
    let places = volumes.unwrap_or_default().into_iter();
    places.flat_map(|volume| volume.places).collect()
}

pub(super) fn eject(roots: &[&Path]) -> Result<Ejected, EjectError> {
    let _quiet = Quiet::new();
    let no = |kind: io::ErrorKind| EjectError::Other(kind.into());
    let mut there = roots.iter().filter(|root| is_mounted(root));
    let first = there.next().ok_or_else(|| no(io::ErrorKind::NotFound))?;
    // Whoever calls this got the volumes from the list of the drives. A wrong one must not take out the
    // disk of the system, nor one of another disk the disk of the first.
    let going = going(first).ok_or_else(|| no(io::ErrorKind::Unsupported))?;
    let goes = |root: &&Path| {
        let disk = volume_of(root).ok().and_then(|volume| number_of(&volume));
        disk.is_some_and(|disk| going.disks.contains(&disk))
    };
    if !there.all(goes) {
        return Err(no(io::ErrorKind::Unsupported));
    }
    let mut volumes = volumes_on(&going.disks);
    if volumes.is_empty() {
        volumes.push(Volume {
            device: going.volume,
            places: vec![first.to_path_buf()],
        });
    }
    let places: Vec<&Path> = volumes
        .iter()
        .flat_map(|volume| volume.places.iter().map(PathBuf::as_path))
        .collect();
    // A watch keeps its folder open, and a tab that shows the disk watches it. Those of a disk that
    // stays are taken up again as this ends.
    let _let_go: Vec<LetGo> = places
        .iter()
        .filter_map(|place| VPath::local(place).ok()?.to_extended_length())
        .map(|place| let_go_of(&place))
        .collect();
    match going.way {
        Some((Way::Device, Some(device))) => patiently(PATIENCE, || eject_device(device))?,
        Some((Way::Medium, _)) => eject_medium(&volumes)?,
        _ => return Err(no(io::ErrorKind::Unsupported)),
    }
    // Windows takes the letters away after it has answered. One that is there again after that, as that
    // of a card in a reader that cannot let go, is mounted, and may be written to.
    wait_until_gone(LAST_LOOK, || places.iter().any(|place| is_mounted(place)))?;
    Ok(if going.is_image {
        Ejected::Unmounted
    } else {
        Ejected::Free
    })
}

/// A volume of this machine.
struct Volume {
    device: PathBuf,
    /// Its top folders: the letter, and the folders that it is mounted on; none for one that only its
    /// device leads to.
    places: Vec<PathBuf>,
}

/// The volumes that are on `disks`, also those that Windows shows nowhere. No server is asked anything.
fn volumes_on(disks: &[Number]) -> Vec<Volume> {
    /// `\\?\Volume{` with a GUID in it, a backslash and the NUL.
    const NAME_LEN: usize = 50;

    let mut volumes = Vec::new();
    let mut name = [0_u16; NAME_LEN];
    // SAFETY: `name` is a writable buffer whose length the binding passes along, here and below; the
    // search is closed after the last use of it.
    let Ok(search) = (unsafe { FindFirstVolumeW(&mut name) }) else {
        return volumes;
    };
    loop {
        let top = until_nul(&name);
        // With the backslash at its end it is the top folder, without it the device.
        let device = PathBuf::from(top.trim_end_matches('\\'));
        if number_of(&device).is_some_and(|disk| disks.contains(&disk)) {
            let places = places_of(&top);
            volumes.push(Volume { device, places });
        }
        // SAFETY: as above.
        if unsafe { FindNextVolumeW(search, &mut name) }.is_err() {
            break;
        }
    }
    // SAFETY: as above.
    let _ = unsafe { FindVolumeClose(search) };
    volumes
}

/// Where the volume with the name `top` is mounted.
fn places_of(top: &str) -> Vec<PathBuf> {
    let top = wide(OsStr::new(top));
    let mut places = vec![0_u16; MAX_PATH as usize];
    let mut needed = 0_u32;
    // Once more with the room that it says it needs.
    for _ in 0..2 {
        // SAFETY: `top` ends in NUL, `places` is a writable buffer whose length the binding passes
        // along, and `needed` a writable count; all outlive the call.
        let found = unsafe {
            GetVolumePathNamesForVolumeNameW(
                PCWSTR(top.as_ptr()),
                Some(&mut places),
                &raw mut needed,
            )
        };
        if found.is_ok() {
            // Each ends in NUL, and one more follows the last.
            let texts = places.split(|&unit| unit == 0);
            let texts = texts.take_while(|text| !text.is_empty());
            return texts.map(|text| OsString::from_wide(text).into()).collect();
        }
        places.resize((needed as usize).max(places.len()), 0);
    }
    Vec::new()
}

/// The device of the volume with the top folder `root`.
fn volume_of(root: &Path) -> io::Result<PathBuf> {
    match keeper_of(root)? {
        Keeper::Volume { device, .. } => Ok(device),
        Keeper::Server(_) => Err(io::ErrorKind::Unsupported.into()),
    }
}

/// The device to eject for the disk `own`, when there is one, and the other disks that are in it, as
/// far as they say which they are.
fn device_of(own: Number) -> io::Result<(Option<u32>, Vec<Option<Number>>)> {
    let own = Some(own);
    let disks = Disks::new()?.all().into_iter();
    let disks: Vec<(u32, Option<Number>)> = disks
        .map(|(device, path)| (device, number_of(&path)))
        .collect();
    let device = disks.iter().find(|(_, number)| *number == own);
    let Some(device) = device.and_then(|(device, _)| to_eject(*device)) else {
        return Ok((None, Vec::new()));
    };
    let others = disks.iter().filter(|(_, number)| *number != own);
    let others = others.filter(|(other, _)| to_eject(*other) == Some(device));
    Ok((Some(device), others.map(|(_, number)| *number).collect()))
}

/// The disks that are plugged in, as Windows lists them.
struct Disks(HDEVINFO);

impl Disks {
    fn new() -> io::Result<Disks> {
        // SAFETY: the class is a constant, no name and no window are given, and the list that comes back
        // is destroyed when this is dropped.
        unsafe {
            SetupDiGetClassDevsW(
                Some(std::ptr::from_ref(&GUID_DEVINTERFACE_DISK)),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        }
        .map(Disks)
        .map_err(|e| to_io(&e))
    }

    /// Each disk's device (a `DEVINST`), and the path that opens it.
    fn all(&self) -> Vec<(u32, PathBuf)> {
        let interfaces = (0..).map_while(|index| self.interface(index));
        interfaces
            .filter_map(|disk| self.opened_by(&disk))
            .collect()
    }

    /// `None` after the last.
    fn interface(&self, index: u32) -> Option<SP_DEVICE_INTERFACE_DATA> {
        let mut disk = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_as_u32::<SP_DEVICE_INTERFACE_DATA>().ok()?,
            ..SP_DEVICE_INTERFACE_DATA::default()
        };
        // SAFETY: the list is there for as long as `self`, and `disk` is a writable structure that says
        // its size.
        unsafe {
            SetupDiEnumDeviceInterfaces(
                self.0,
                None,
                std::ptr::from_ref(&GUID_DEVINTERFACE_DISK),
                index,
                &raw mut disk,
            )
        }
        .ok()?;
        Some(disk)
    }

    fn opened_by(&self, disk: &SP_DEVICE_INTERFACE_DATA) -> Option<(u32, PathBuf)> {
        /// Before the path in the structure: its size.
        const HEAD: usize = size_of::<u32>();

        let mut needed = 0_u32;
        // SAFETY: the list is there for as long as `self`, and `disk` is of it. Without a buffer the
        // call only writes how large one is to be, and fails, which is expected.
        let _ = unsafe {
            SetupDiGetDeviceInterfaceDetailW(self.0, disk, None, 0, Some(&raw mut needed), None)
        };
        // Of `u32`, for the structure begins with one.
        let words = (needed as usize)
            .max(size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>())
            .div_ceil(size_of::<u32>());
        let mut detail = vec![0_u32; words];
        // What the structure says is its own size, with one unit of the path, not that of the buffer.
        detail[0] = size_as_u32::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>().ok()?;
        let mut device = SP_DEVINFO_DATA {
            cbSize: size_as_u32::<SP_DEVINFO_DATA>().ok()?,
            ..SP_DEVINFO_DATA::default()
        };
        // SAFETY: as above; `detail` is a writable buffer of at least `needed` bytes, aligned as the
        // structure is, and `device` a writable structure that says its size.
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                self.0,
                disk,
                Some(detail.as_mut_ptr().cast()),
                needed,
                None,
                Some(&raw mut device),
            )
        }
        .ok()?;
        let bytes: Vec<u8> = detail.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let path = units_of(&bytes[HEAD..]);
        Some((device.DevInst, OsString::from_wide(&path).into()))
    }
}

impl Drop for Disks {
    fn drop(&mut self) {
        // SAFETY: the list is this one's own, and is not used after this.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// The device to eject for the disk `device`: itself, or one that it is in.
fn to_eject(mut device: u32) -> Option<u32> {
    // The tree of the devices is not as deep as this, so that the walk ends in any case.
    for _ in 0..16 {
        let service = text_of(&property(device, CM_DRP_SERVICE));
        let capabilities = property(device, CM_DRP_CAPABILITIES);
        let capabilities = capabilities.first_chunk().copied().map(u32::from_ne_bytes);
        match step(&id_of(device)?, &service, capabilities.unwrap_or(0)) {
            Step::This => return Some(device),
            Step::Nowhere => return None,
            Step::Up => {}
        }
        let mut above = 0_u32;
        // SAFETY: it writes the number of the device above to a live variable.
        let found = unsafe { CM_Get_Parent(&raw mut above, device, 0) };
        if found != CR_SUCCESS {
            return None;
        }
        device = above;
    }
    None
}

/// The name of a device in the system (`USB\VID_0781&PID_5581\4C53`).
fn id_of(device: u32) -> Option<String> {
    let mut id = [0_u16; MAX_DEVICE_ID_LEN as usize + 1];
    // SAFETY: `id` is a writable buffer whose length the binding passes along.
    let found = unsafe { CM_Get_Device_IDW(device, &mut id, 0) };
    (found == CR_SUCCESS).then(|| until_nul(&id))
}

/// The value of the `property` of a device; empty when it has none, or one that is longer than what is
/// asked for here.
fn property(device: u32, property: u32) -> Vec<u8> {
    let mut value = vec![0_u8; 512];
    let mut length = 512_u32;
    // SAFETY: `value` is a writable buffer of `length` bytes, which the call writes how many it filled
    // to.
    let found = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            device,
            property,
            None,
            Some(value.as_mut_ptr().cast()),
            &raw mut length,
            0,
        )
    };
    let length = if found == CR_SUCCESS { length } else { 0 };
    value.truncate(length as usize);
    value
}

fn text_of(value: &[u8]) -> String {
    String::from_utf16_lossy(&units_of(value))
}

/// The UTF-16 text in `bytes`, which ends at the first NUL.
fn units_of(bytes: &[u8]) -> Vec<u16> {
    let units = bytes.as_chunks().0.iter();
    units
        .map(|unit| u16::from_ne_bytes(*unit))
        .take_while(|&unit| unit != 0)
        .collect()
}

fn until_nul(units: &[u16]) -> String {
    let end = units.iter().position(|&unit| unit == 0);
    String::from_utf16_lossy(&units[..end.unwrap_or(units.len())])
}

/// Has Windows eject `device`. With room for the reason of a refusal it shows no window of its own.
fn eject_device(device: u32) -> Result<(), EjectError> {
    let mut veto = PNP_VETO_TYPE(0);
    let mut name = [0_u16; MAX_PATH as usize];
    // SAFETY: `veto` is a live variable and `name` a writable buffer whose length the binding passes
    // along; both outlive the call.
    let code = unsafe { CM_Request_Device_EjectW(device, Some(&raw mut veto), Some(&mut name), 0) };
    match answer(code.0, veto.0, &until_nul(&name)) {
        Answer::Gone => Ok(()),
        Answer::InUse(by) => Err(EjectError::InUse { by }),
        Answer::Refused(kind) => {
            let text = format!("CONFIGRET {} with veto {}", code.0, veto.0);
            Err(EjectError::Other(io::Error::new(kind, text)))
        }
    }
}

/// Has the drive of `volumes` let go of what is in it, once nothing uses that.
fn eject_medium(volumes: &[Volume]) -> Result<(), EjectError> {
    // All are locked before the first is dismounted: one that is in use leaves the others as they are.
    // A lock writes what waits, and goes with the handle.
    let mut locked = Vec::new();
    for volume in volumes {
        let opened = match open_to_eject(&volume.device) {
            // What is not there any more, nobody has to wait for.
            Err(error) if said_by(&error) == Answer::Gone => continue,
            opened => opened.map_err(EjectError::Other)?,
        };
        let is_there = patiently(PATIENCE, || {
            let Err(error) = control(&opened, FSCTL_LOCK_VOLUME, None) else {
                return Ok(true);
            };
            match said_by(&error) {
                Answer::Gone => Ok(false),
                Answer::InUse(by) => Err(EjectError::InUse { by }),
                Answer::Refused(_) => Err(EjectError::Other(error)),
            }
        })?;
        if is_there {
            locked.push(opened);
        }
    }
    let Some(drive) = locked.first() else {
        return Ok(());
    };
    for volume in &locked {
        control(volume, FSCTL_DISMOUNT_VOLUME, None).map_err(EjectError::Other)?;
    }
    let free = PREVENT_MEDIA_REMOVAL {
        PreventMediaRemoval: false,
    };
    // A drive that has no such lock says that it does not know the request.
    let _ = control(drive, IOCTL_STORAGE_MEDIA_REMOVAL, Some(&free));
    control(drive, IOCTL_STORAGE_EJECT_MEDIA, None).map_err(EjectError::Other)?;
    // Windows mounts what is still in the drive as soon as the locks go: they stay until it is out.
    wait_until_gone(LAST_LOOK, || {
        let refused = control(drive, IOCTL_STORAGE_CHECK_VERIFY, None).err();
        is_still_in(refused.map(|error| code_of(&error)))
    })
}

/// What an `error` says of a volume that is to be locked.
fn said_by(error: &io::Error) -> Answer {
    lock_answer(code_of(error), error.kind())
}

/// The number that Windows gave for `error`; 0 for one that is not of Windows.
fn code_of(error: &io::Error) -> u32 {
    let code = error.raw_os_error();
    code.and_then(|code| code.try_into().ok())
        .unwrap_or_default()
}

/// Opens the device `volume` to be locked. A disc, and a card that is read-only, can only be read.
fn open_to_eject(volume: &Path) -> io::Result<File> {
    let read = || File::options().read(true).open(volume);
    match File::options().read(true).write(true).open(volume) {
        Err(_) => read(),
        opened => opened,
    }
}

/// Has the driver of `volume` do what `code` says.
fn control(volume: &File, code: u32, with: Option<&PREVENT_MEDIA_REMOVAL>) -> io::Result<()> {
    let size = with.map_or(Ok(0), |_| size_as_u32::<PREVENT_MEDIA_REMOVAL>())?;
    let mut returned = 0_u32;
    // SAFETY: the handle belongs to `volume`, which stays open for the call. `with` is a structure of
    // the size given, or none, no answer is asked for, and `returned` is a writable count, which a call
    // without an `OVERLAPPED` needs.
    unsafe {
        DeviceIoControl(
            HANDLE(volume.as_raw_handle()),
            code,
            with.map(|with| std::ptr::from_ref(with).cast()),
            size,
            None,
            0,
            Some(&raw mut returned),
            None,
        )
    }
    .map_err(|e| to_io(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The top folder of the volume that Windows is on.
    fn system() -> PathBuf {
        let folder = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        folder.ancestors().last().unwrap().to_path_buf()
    }

    #[test]
    fn the_disk_of_the_system_stays() {
        assert_eq!(ejects(&system()), None);
        assert_eq!(ejects(Path::new(r"\\localhost\none\")), None);
        let answer = eject(&[system().as_path()]);
        assert!(
            matches!(&answer, Err(EjectError::Other(error)) if error.kind() == io::ErrorKind::Unsupported),
            "{answer:?}"
        );
    }

    #[test]
    fn the_devices_of_the_disks_are_found() {
        let _quiet = Quiet::new();
        let volume = volume_of(&system()).unwrap();
        let number = number_of(&volume).unwrap();
        let disks = Disks::new().unwrap().all();
        let own = disks
            .iter()
            .find(|(_, path)| number_of(path) == Some(number));
        let (device, path) = own.unwrap_or_else(|| panic!("{number:?} of {disks:?}"));
        assert!(path.to_string_lossy().starts_with(r"\\?\"), "{path:?}");
        // A name of its own, and what the walk up to the machine asks of each.
        let id = id_of(*device).unwrap();
        assert!(id.contains('\\'), "{id}");
        assert!(!property(*device, CM_DRP_CAPABILITIES).is_empty(), "{id}");
        let service = text_of(&property(*device, CM_DRP_SERVICE));
        assert!(service.eq_ignore_ascii_case("disk"), "{id}: {service}");
        let _ = to_eject(*device);
        assert!(device_of(number).is_ok());
        assert!(description(&volume).is_ok());
    }

    #[test]
    fn all_the_volumes_of_a_disk_are_found() {
        let _quiet = Quiet::new();
        let system = system();
        let volume = volume_of(&system).unwrap();
        let volumes = volumes_on(&[number_of(&volume).unwrap()]);
        let own = volumes.iter().find(|found| found.device == volume);
        let own = own.unwrap_or_else(|| panic!("{volume:?} is on its disk"));
        assert!(own.places.contains(&system), "{:?}", own.places);
        assert!(volumes_on(&[]).is_empty());
        // What stays has no others that go with it.
        assert_eq!(all_of(&[system.as_path()]), Vec::<PathBuf>::new());
    }
}

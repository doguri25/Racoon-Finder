//! What the numbers and the names mean that Windows and the kernel of Linux give for a disk (see the
//! module above): the reading of them is each system's, and this is the same on all of them.

#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "each system reads values of its own; all are tested on every system"
    )
)]

use std::io;
use std::path::{Component, Path};

use crate::disk::GO_TOGETHER;

/// What `GetDriveTypeW` gives; kept here so that the feature module that defines them is not needed.
pub(super) const DRIVE_REMOVABLE: u32 = 2;
pub(super) const DRIVE_REMOTE: u32 = 4;
pub(super) const DRIVE_CDROM: u32 = 5;

/// Of `STORAGE_BUS_TYPE`, what a disk hangs on that the user takes away.
const BUS_1394: u32 = 4;
const BUS_USB: u32 = 7;
const BUS_SD: u32 = 12;
const BUS_MMC: u32 = 13;
/// A disk that a program plays.
const BUS_VIRTUAL: u32 = 14;
/// A disk image (VHD) that the user has mounted.
const BUS_FILE_BACKED: u32 = 15;

/// `CM_DEVCAP_REMOVABLE` of a device's capabilities.
const REMOVABLE: u32 = 4;

/// What a disk says of itself (`STORAGE_DEVICE_DESCRIPTOR`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Described {
    /// Its media can be taken out of it, as the system sees it: a card reader, and most sticks.
    pub(crate) removable: bool,
    pub(crate) bus: u32,
    /// What its maker calls it; empty when it does not say.
    pub(crate) product: String,
}

/// Reads the bytes of a `STORAGE_DEVICE_DESCRIPTOR`, with the texts behind it. `None` when they are too
/// few to be one.
///
/// It is read by its places and not as the structure: that has a `bool` where a device may answer with
/// a number that is neither 0 nor 1.
pub(super) fn described(answer: &[u8]) -> Option<Described> {
    const REMOVABLE_MEDIA: usize = 10;
    const PRODUCT_OFFSET: usize = 16;
    const BUS_TYPE: usize = 28;

    let number = |at: usize| {
        let bytes = answer.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let bus = number(BUS_TYPE)?;
    // 0 says that there is no text.
    let product = number(PRODUCT_OFFSET)
        .filter(|&offset| offset > 0)
        .and_then(|offset| answer.get(usize::try_from(offset).ok()?..))
        .and_then(|text| text.split(|&byte| byte == 0).next())
        .unwrap_or_default();
    Some(Described {
        removable: *answer.get(REMOVABLE_MEDIA)? != 0,
        bus,
        product: String::from_utf8_lossy(product).trim().to_owned(),
    })
}

/// Whether the user takes away what a drive letter of this `kind` (`GetDriveTypeW`) is on: a stick, an
/// external disk, a card, a disc (whoever asks has found one in the drive) or a mounted image. `None`
/// for a disk that says nothing of itself.
pub(crate) fn is_taken_away(kind: u32, disk: Option<&Described>) -> bool {
    match kind {
        DRIVE_REMOTE => false,
        DRIVE_REMOVABLE | DRIVE_CDROM => true,
        _ => disk.is_some_and(|disk| {
            let buses = [BUS_1394, BUS_USB, BUS_SD, BUS_MMC, BUS_FILE_BACKED];
            disk.removable || buses.contains(&disk.bus)
        }),
    }
}

/// Whether the disk is nothing that the user could take away once it is gone: an image, whose drive
/// Windows plays itself.
pub(crate) fn is_image(disk: &Described) -> bool {
    [BUS_VIRTUAL, BUS_FILE_BACKED].contains(&disk.bus)
}

/// Whether the disk is a card in a reader on USB, by the name that its maker gave the reader: Windows
/// says the same of one with a single slot as of a stick. A reader that is ejected as a stick is gone
/// until it is plugged in anew, and one that is built in until the machine starts anew.
fn is_card_reader(disk: &Described) -> bool {
    const NAMES: [&str; 9] = [
        "CARD",
        "READER",
        "CRW",
        "SD/MMC",
        "MS/MS-PRO",
        "SM/XD",
        "COMPACT FLASH",
        "STORAGE DEVICE",
        "MASSSTORAGECLASS",
    ];
    let product = disk.product.to_uppercase();
    disk.removable && disk.bus == BUS_USB && NAMES.iter().any(|name| product.contains(name))
}

/// How a disk is taken out of Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// The device goes, with the disk.
    Device,
    /// The device stays, and lets go of what is in it.
    Medium,
}

/// The way for a `disk` in a drive of this `kind`; `None` when it has none. `has_device` says whether
/// there is a device that can be ejected for it, and `holds_others` whether other disks are in that one:
/// the slots of a card reader, of which the user takes out one card.
///
/// Two disks in one box have no media to let go of. They go together, and Windows asks what uses either.
pub(super) fn way(
    kind: u32,
    disk: &Described,
    has_device: bool,
    holds_others: bool,
) -> Option<Way> {
    let has_medium = disk.removable && (!has_device || holds_others || is_card_reader(disk));
    if kind == DRIVE_CDROM || has_medium {
        Some(Way::Medium)
    } else {
        has_device.then_some(Way::Device)
    }
}

/// A disk of Windows: the kind of its device, and its number among those (`STORAGE_DEVICE_NUMBER`).
pub(crate) type Number = (u32, u32);

/// All the disks that go when `own` is taken out in this `way`, in the order of their numbers, where
/// `others` are in the device that is ejected for it: all in one box go with it. Whichever of them it
/// is asked for, the answer is the same.
pub(super) fn going(way: Option<Way>, own: Number, others: &[Number]) -> Vec<Number> {
    let mut disks = vec![own];
    if way == Some(Way::Device) {
        disks.extend(others);
    }
    disks.sort_unstable();
    disks
}

/// The name of the disks that go together, which [`DiskId::is_still`](crate::DiskId::is_still) takes apart.
pub(super) fn name_of(disks: &[Number]) -> String {
    let names = disks
        .iter()
        .map(|(kind, number)| format!("{kind}:{number}"));
    names.collect::<Vec<_>>().join(GO_TOGETHER)
}

/// What is done with a device on the way up from a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// It is the one to eject.
    This,
    /// The one it is in, or on, may be.
    Up,
    /// None is: what follows holds more than the disk.
    Nowhere,
}

/// The step from the device with the name `id`, the driver `service` and the `capabilities`. A hub is
/// never ejected, with all that is plugged into it, nor is what is built into the machine, as the
/// controllers: those also say that they are removable in some machines.
pub(super) fn step(id: &str, service: &str, capabilities: u32) -> Step {
    let starts = |text: &str, with: &str| {
        text.get(..with.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(with))
    };
    let is_hub = starts(service, "usbhub") || starts(id, r"USB\ROOT_HUB");
    let built_in = [r"PCI\", r"ACPI\", r"ROOT\", r"HTREE\"];
    if is_hub || built_in.iter().any(|bus| starts(id, bus)) {
        Step::Nowhere
    } else if capabilities & REMOVABLE != 0 {
        Step::This
    } else {
        Step::Up
    }
}

/// What came of asking Windows to eject a device.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answer {
    /// It went, or was gone already.
    Gone,
    /// Something has it open: the program's name, where Windows gives one.
    InUse(Option<String>),
    Refused(io::ErrorKind),
}

/// What the `code` (`CONFIGRET`) of `CM_Request_Device_EjectW` says, with the kind of the `veto`
/// (`PNP_VETO_TYPE`) and what it `named`.
///
/// The veto counts also where the code is that of a success. What it names is a program only for two of
/// the kinds: for the others it is a device or a driver, which says nothing to the user.
pub(super) fn answer(code: u32, veto: i32, named: &str) -> Answer {
    const SUCCESS: u32 = 0;
    const NO_SUCH_DEVICE: u32 = 13;
    const REMOVE_VETOED: u32 = 23;
    const ACCESS_DENIED: u32 = 51;

    match (code, veto) {
        (SUCCESS, 0) | (NO_SUCH_DEVICE, _) => Answer::Gone,
        (ACCESS_DENIED, _) => Answer::Refused(io::ErrorKind::PermissionDenied),
        (SUCCESS | REMOVE_VETOED, _) => match veto {
            // PNP_VetoWindowsApp, PNP_VetoWindowsService.
            3 | 4 => Answer::InUse(program(named)),
            // PNP_VetoTypeUnknown, PNP_VetoPendingClose, PNP_VetoOutstandingOpen, and PNP_VetoDevice,
            // which the volume gives for a file that is open on it.
            0 | 2 | 5 | 6 => Answer::InUse(None),
            // PNP_VetoInsufficientRights.
            12 => Answer::Refused(io::ErrorKind::PermissionDenied),
            // PNP_VetoAlreadyRemoved.
            13 => Answer::Gone,
            _ => Answer::Refused(io::ErrorKind::Other),
        },
        _ => Answer::Refused(io::ErrorKind::Other),
    }
}

/// What the error `code` of Windows says of a volume that was to be locked (`FSCTL_LOCK_VOLUME`), where
/// `kind` is what it is for any other thing. A lock is refused for whatever is open on it.
pub(super) fn lock_answer(code: u32, kind: io::ErrorKind) -> Answer {
    match code {
        // ERROR_ACCESS_DENIED, which is not about rights here: opening it would have shown those. Then
        // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
        5 | 32 | 33 => Answer::InUse(None),
        _ if is_no_medium(code) => Answer::Gone,
        _ => Answer::Refused(kind),
    }
}

/// Whether the error `code` of Windows says that the medium, or the whole drive, is not there any more.
fn is_no_medium(code: u32) -> bool {
    // ERROR_FILE_NOT_FOUND, ERROR_NOT_READY, ERROR_NO_SUCH_DEVICE, ERROR_NO_MEDIA_IN_DRIVE,
    // ERROR_DEVICE_NOT_CONNECTED, ERROR_DEVICE_REMOVED.
    [2, 21, 433, 1112, 1167, 1617].contains(&code)
}

/// Whether a drive that has let go of its medium still has it, by the error `code` that it gives when
/// it is asked (`IOCTL_STORAGE_CHECK_VERIFY`), or none. One that does not say is not waited for: the
/// volumes tell then.
pub(super) fn is_still_in(code: Option<u32>) -> bool {
    /// There is one, which may be another than before.
    const MEDIA_CHANGED: u32 = 1110;

    code.is_none_or(|code| code == MEDIA_CHANGED)
}

/// The program in what a veto names, which may be its file's whole path.
fn program(named: &str) -> Option<String> {
    let name = named.rsplit(['\\', '/']).next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// What the error `name` of `UDisks2`, or of the bus, says of a disk, with its `text`.
pub(super) fn udisks_answer(name: &str, text: &str) -> Answer {
    let bus = name.strip_prefix("org.freedesktop.DBus.Error.");
    let udisks = name.strip_prefix("org.freedesktop.UDisks2.Error.");
    match (udisks, bus) {
        (Some("NotMounted"), _) => Answer::Gone,
        (Some("DeviceBusy" | "AlreadyUnmounting"), _) => Answer::InUse(None),
        // What a tool of the system said, of which only the text tells more.
        (Some("Failed"), _) if text.to_lowercase().contains("busy") => Answer::InUse(None),
        // Also where the user has closed the question for the password.
        (Some("NotAuthorized" | "NotAuthorizedCanObtain" | "NotAuthorizedDismissed"), _)
        | (_, Some("AccessDenied")) => Answer::Refused(io::ErrorKind::PermissionDenied),
        (Some("Timedout"), _) | (_, Some("NoReply" | "Timeout" | "TimedOut")) => {
            Answer::Refused(io::ErrorKind::TimedOut)
        }
        // Without a service of the name, or one that starts, there is no `UDisks2` here.
        (Some("NotSupported"), _) | (_, Some("ServiceUnknown" | "NameHasNoOwner")) => {
            Answer::Refused(io::ErrorKind::Unsupported)
        }
        (_, Some(error)) if error.starts_with("Spawn.") => {
            Answer::Refused(io::ErrorKind::Unsupported)
        }
        _ => Answer::Refused(io::ErrorKind::Other),
    }
}

/// Whether the user takes away the disk that the kernel of Linux keeps in the folder `disk` below
/// `/sys/devices`: its media comes out, it is a memory card, or it hangs on USB or `FireWire`.
pub(super) fn is_taken_away_by_sys(disk: &Path) -> bool {
    let says = |name: &str| std::fs::read_to_string(disk.join(name)).unwrap_or_default();
    // A chip that is built in (eMMC) is on the bus of the cards too, as `MMC`.
    says("removable").trim() == "1"
        || says("device/type").trim() == "SD"
        || disk.components().any(|part| match part {
            Component::Normal(name) => name.to_str().is_some_and(is_outer_bus),
            _ => false,
        })
}

/// Whether a folder of `/sys/devices` with this `name` is that of a USB bus (`usb2`) or of a device on
/// `FireWire` (`fw1`).
fn is_outer_bus(name: &str) -> bool {
    ["usb", "fw"].iter().any(|bus| {
        name.strip_prefix(bus).is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXED: u32 = 3;
    const RAM: u32 = 6;

    fn disk(removable: bool, bus: u32) -> Described {
        Described {
            removable,
            bus,
            product: String::new(),
        }
    }

    /// The bytes that a disk answers with.
    fn answered(removable: u8, bus: u32, product: Option<&str>) -> Vec<u8> {
        let mut bytes = vec![0_u8; 40];
        bytes[10] = removable;
        bytes[28..32].copy_from_slice(&bus.to_le_bytes());
        if let Some(product) = product {
            // The maker's name stands before it.
            bytes.extend(b"Generic \0");
            let at = u32::try_from(bytes.len()).unwrap();
            bytes[16..20].copy_from_slice(&at.to_le_bytes());
            bytes.extend(product.as_bytes());
            bytes.push(0);
            bytes.extend(b"1.00\0");
        }
        bytes
    }

    #[test]
    fn what_a_disk_says_of_itself_is_read() {
        let reader = described(&answered(1, 7, Some("SD/MMC          "))).unwrap();
        assert_eq!(
            reader,
            Described {
                removable: true,
                bus: 7,
                product: "SD/MMC".to_owned(),
            }
        );
        // Any number but 0 is a yes, and a disk need not have a name.
        assert_eq!(described(&answered(255, 7, None)), Some(disk(true, 7)));
        assert_eq!(described(&answered(0, 17, None)), Some(disk(false, 17)));
        // A text that is said to be where nothing is.
        let mut lost = answered(0, 11, None);
        lost[16..20].copy_from_slice(&4000_u32.to_le_bytes());
        assert_eq!(described(&lost), Some(disk(false, 11)));
        assert_eq!(described(&answered(0, 11, None)[..20]), None);
        assert_eq!(described(&[]), None);
    }

    #[test]
    fn the_disks_in_one_box_go_together() {
        let (one, other) = ((7, 2), (7, 3));
        let both = going(Some(Way::Device), one, &[other]);
        assert_eq!(both, [one, other]);
        assert_eq!(going(Some(Way::Device), other, &[one]), both);
        assert_eq!(name_of(&both), "7:2+7:3");
        // The other slots of a card reader keep their cards.
        assert_eq!(going(Some(Way::Medium), other, &[one]), [other]);
        assert_eq!(going(None, one, &[other]), [one]);
        assert_eq!(name_of(&[one]), "7:2");
    }

    #[test]
    fn an_image_is_nothing_to_take_away() {
        for (bus, image) in [(14, true), (15, true), (7, false), (12, false), (0, false)] {
            assert_eq!(is_image(&disk(false, bus)), image, "{bus}");
        }
    }

    #[test]
    fn only_what_is_open_on_a_volume_uses_it() {
        let kind = io::ErrorKind::Other;
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
        for code in [5, 32, 33] {
            assert_eq!(lock_answer(code, kind), Answer::InUse(None), "{code}");
        }
        for code in GONE {
            assert_eq!(lock_answer(code, kind), Answer::Gone, "{code}");
        }
        // ERROR_INVALID_FUNCTION, ERROR_WRITE_PROTECT, ERROR_CRC, ERROR_IO_DEVICE.
        for code in [1, 19, 23, 1117] {
            assert_eq!(lock_answer(code, kind), Answer::Refused(kind), "{code}");
        }
    }

    /// `ERROR_FILE_NOT_FOUND`, `ERROR_NOT_READY`, `ERROR_NO_SUCH_DEVICE`, `ERROR_NO_MEDIA_IN_DRIVE`,
    /// `ERROR_DEVICE_NOT_CONNECTED` and `ERROR_DEVICE_REMOVED`.
    const GONE: [u32; 6] = [2, 21, 433, 1112, 1167, 1617];

    #[test]
    fn a_drive_says_whether_it_has_let_go() {
        // It has none to tell, or says that it is another one (ERROR_MEDIA_CHANGED).
        assert!(is_still_in(None));
        assert!(is_still_in(Some(1110)));
        for code in GONE {
            assert!(!is_still_in(Some(code)), "{code}");
        }
        // One that does not know the question.
        for code in [1, 50, 87] {
            assert!(!is_still_in(Some(code)), "{code}");
        }
    }

    #[test]
    fn the_disks_the_user_takes_away_are_told() {
        for (bus, taken) in [
            (4, true),
            (7, true),
            (12, true),
            (13, true),
            (15, true),
            // Unknown, SCSI, ATA, RAID, iSCSI, SAS, SATA, virtual, Storage Spaces, NVMe, UFS.
            (0, false),
            (1, false),
            (3, false),
            (8, false),
            (9, false),
            (10, false),
            (11, false),
            (14, false),
            (16, false),
            (17, false),
            (19, false),
        ] {
            assert_eq!(
                is_taken_away(FIXED, Some(&disk(false, bus))),
                taken,
                "{bus}"
            );
        }
        // A card reader inside of the machine, which hangs on a bus of the machine's.
        assert!(is_taken_away(DRIVE_REMOVABLE, Some(&disk(true, 1))));
        assert!(is_taken_away(FIXED, Some(&disk(true, 1))));
        assert!(is_taken_away(DRIVE_REMOVABLE, None));
        // A disc, whatever its drive hangs on: that of an image is on a bus of its own.
        assert!(is_taken_away(DRIVE_CDROM, Some(&disk(true, 11))));
        assert!(is_taken_away(DRIVE_CDROM, None));
        // A share, and a disk of which nothing is known.
        assert!(!is_taken_away(DRIVE_REMOTE, Some(&disk(true, 7))));
        assert!(!is_taken_away(FIXED, None));
        assert!(!is_taken_away(RAM, None));
    }

    #[test]
    fn a_card_reader_is_known_by_its_name() {
        let named = |product: &str, removable, bus| Described {
            removable,
            bus,
            product: product.to_owned(),
        };
        for product in [
            "SD/MMC",
            "Card  Reader",
            "USB3.0 CRW   -SD",
            "STORAGE DEVICE",
            "MassStorageClass",
            "Compact Flash",
        ] {
            assert!(is_card_reader(&named(product, true, 7)), "{product}");
        }
        for product in ["Ultra Fit", "DataTraveler 3.0", "Flash Disk", ""] {
            assert!(!is_card_reader(&named(product, true, 7)), "{product}");
        }
        // An external disk has no media to take out, and a card on the bus of the cards is a device.
        assert!(!is_card_reader(&named("STORAGE DEVICE", false, 7)));
        assert!(!is_card_reader(&named("SD Card", true, 12)));
    }

    #[test]
    fn a_disk_goes_with_its_device_or_out_of_it() {
        let stick = disk(true, BUS_USB);
        let external = disk(false, BUS_USB);
        let reader = Described {
            product: "SD/MMC CRW".to_owned(),
            ..stick.clone()
        };
        for (kind, disk, has_device, holds_others, expected) in [
            (DRIVE_REMOVABLE, &stick, true, false, Some(Way::Device)),
            (DRIVE_REMOVABLE, &reader, true, false, Some(Way::Medium)),
            // A reader with two slots, whatever its name, and one that is built in.
            (DRIVE_REMOVABLE, &stick, true, true, Some(Way::Medium)),
            (DRIVE_REMOVABLE, &stick, false, false, Some(Way::Medium)),
            (FIXED, &external, true, false, Some(Way::Device)),
            (FIXED, &external, true, true, Some(Way::Device)),
            (FIXED, &external, false, false, None),
            // The drive of a disc stays, also one that is on USB itself.
            (DRIVE_CDROM, &stick, true, false, Some(Way::Medium)),
            (
                DRIVE_CDROM,
                &Described::default(),
                false,
                false,
                Some(Way::Medium),
            ),
        ] {
            assert_eq!(
                way(kind, disk, has_device, holds_others),
                expected,
                "{kind} {disk:?} {has_device} {holds_others}"
            );
        }
    }

    #[test]
    fn the_device_to_eject_is_the_first_that_can_be_removed() {
        // What the system has on the devices above a stick, and above a disk that is built in.
        const SURPRISE: u32 = 0x80;
        const UNIQUE: u32 = 0x10;
        let stick = r"USBSTOR\DISK&VEN_SANDISK&PROD_ULTRA\4C53&0";
        assert_eq!(step(stick, "disk", UNIQUE), Step::Up);
        let device = r"USB\VID_0781&PID_5581\4C53";
        assert_eq!(
            step(device, "USBSTOR", REMOVABLE | SURPRISE | UNIQUE),
            Step::This
        );
        // One that is soldered in does not say so: the hub it is on is not asked.
        assert_eq!(step(device, "USBSTOR", SURPRISE), Step::Up);
        for service in ["USBHUB3", "usbhub", "UsbHub3"] {
            let hub = r"USB\VID_05E3&PID_0610\5&2";
            assert_eq!(step(hub, service, REMOVABLE | SURPRISE), Step::Nowhere);
        }
        assert_eq!(step(r"USB\ROOT_HUB30\4&1", "", REMOVABLE), Step::Nowhere);
        let controller = r"PCI\VEN_10EC&DEV_525A\00000001004CE00000";
        assert_eq!(step(controller, "RTSPER", REMOVABLE), Step::Nowhere);
        assert_eq!(step(r"ROOT\VHDMP\0000", "vhdmp", 0), Step::Nowhere);
        // A card in the slot of the machine and a mounted image are devices of their own.
        let card = r"SD\DISK&GENERIC&SD32G\5&1";
        assert_eq!(step(card, "disk", REMOVABLE), Step::This);
        let image = r"SCSI\DISK&VEN_MSFT&PROD_VIRTUAL_DISK\2&1";
        assert_eq!(step(image, "disk", REMOVABLE), Step::This);
        assert_eq!(step("", "", 0), Step::Up);
    }

    #[test]
    fn a_veto_says_who_keeps_the_disk() {
        let volume = r"STORAGE\Volume\_??_USBSTOR#Disk&Ven_SanDisk";
        let denied = || Answer::Refused(io::ErrorKind::PermissionDenied);
        let refused = || Answer::Refused(io::ErrorKind::Other);
        for (code, veto, named, expected) in [
            (0, 0, "", Answer::Gone),
            (23, 5, volume, Answer::InUse(None)),
            (23, 6, volume, Answer::InUse(None)),
            (23, 2, volume, Answer::InUse(None)),
            // One without a reason: what Windows itself says of it is that the device is in use.
            (23, 0, "", Answer::InUse(None)),
            // The code of a success with a veto is none.
            (0, 5, volume, Answer::InUse(None)),
            (
                23,
                3,
                r"C:\Program Files\Editor\editor.exe",
                Answer::InUse(Some("editor.exe".to_owned())),
            ),
            (23, 4, "WSearch", Answer::InUse(Some("WSearch".to_owned()))),
            (23, 3, " ", Answer::InUse(None)),
            (23, 12, volume, denied()),
            (51, 0, "", denied()),
            (23, 13, volume, Answer::Gone),
            (13, 0, "", Answer::Gone),
            // A driver, or a disk with the page file on it.
            (23, 7, "disk", refused()),
            (19, 0, "", refused()),
        ] {
            assert_eq!(answer(code, veto, named), expected, "{code} {veto} {named}");
        }
    }

    #[test]
    fn the_errors_of_udisks_are_understood() {
        let refused = Answer::Refused;
        for (name, text, expected) in [
            ("UDisks2.Error.NotMounted", "", Answer::Gone),
            ("UDisks2.Error.DeviceBusy", "", Answer::InUse(None)),
            ("UDisks2.Error.AlreadyUnmounting", "", Answer::InUse(None)),
            (
                "UDisks2.Error.Failed",
                "Error unmounting /dev/sdb1: target is busy",
                Answer::InUse(None),
            ),
            (
                "UDisks2.Error.Failed",
                "Error ejecting /dev/sdb",
                refused(io::ErrorKind::Other),
            ),
            (
                "UDisks2.Error.NotAuthorized",
                "",
                refused(io::ErrorKind::PermissionDenied),
            ),
            (
                "UDisks2.Error.NotAuthorizedCanObtain",
                "",
                refused(io::ErrorKind::PermissionDenied),
            ),
            (
                "UDisks2.Error.NotAuthorizedDismissed",
                "",
                refused(io::ErrorKind::PermissionDenied),
            ),
            (
                "UDisks2.Error.Timedout",
                "",
                refused(io::ErrorKind::TimedOut),
            ),
            (
                "UDisks2.Error.NotSupported",
                "",
                refused(io::ErrorKind::Unsupported),
            ),
            (
                "DBus.Error.ServiceUnknown",
                "",
                refused(io::ErrorKind::Unsupported),
            ),
            (
                "DBus.Error.Spawn.ServiceNotFound",
                "",
                refused(io::ErrorKind::Unsupported),
            ),
            ("DBus.Error.NoReply", "", refused(io::ErrorKind::TimedOut)),
            (
                "DBus.Error.AccessDenied",
                "",
                refused(io::ErrorKind::PermissionDenied),
            ),
            (
                "DBus.Error.UnknownMethod",
                "",
                refused(io::ErrorKind::Other),
            ),
        ] {
            let name = format!("org.freedesktop.{name}");
            assert_eq!(udisks_answer(&name, text), expected, "{name} {text}");
        }
        assert_eq!(
            udisks_answer("NotMounted", ""),
            refused(io::ErrorKind::Other)
        );
    }

    #[test]
    fn what_the_kernel_says_of_a_disk_tells_whether_it_is_taken_away() {
        let sys = tempfile::tempdir().unwrap();
        let disk = |at: &str, removable: &str, kind: Option<&str>| {
            // Windows takes no colon in a name, and nothing is read from it here.
            let at = at.replace(':', if cfg!(windows) { "-" } else { ":" });
            let disk = sys.path().join(at);
            std::fs::create_dir_all(disk.join("device")).unwrap();
            std::fs::write(disk.join("removable"), removable).unwrap();
            if let Some(kind) = kind {
                std::fs::write(disk.join("device/type"), kind).unwrap();
            }
            is_taken_away_by_sys(&disk)
        };
        let usb = "pci0000:00/0000:00:14.0/usb2/2-1/2-1:1.0/host6/target6:0:0/6:0:0:0/block";
        assert!(disk(&format!("{usb}/sdb"), "0\n", Some("0\n")));
        assert!(disk(&format!("{usb}/sdc"), "1\n", Some("0\n")));
        assert!(disk("pci0000:00/fw1/fw1.0/host7/block/sdd", "0\n", None));
        // A disc in a drive inside of the machine.
        assert!(disk("pci0000:00/ata2/host1/block/sr0", "1\n", Some("5\n")));
        // A card, and a chip that is built in.
        let card = "platform/mmc_host/mmc0/mmc0:aaaa/block/mmcblk0";
        assert!(disk(card, "0\n", Some("SD\n")));
        let chip = "platform/mmc_host/mmc1/mmc1:0001/block/mmcblk1";
        assert!(!disk(chip, "0\n", Some("MMC\n")));
        assert!(!disk("pci0000:00/nvme/nvme0/nvme0n1", "0\n", None));
        assert!(!disk("virtual/block/usbip/loop0", "0\n", None));
        assert!(!is_taken_away_by_sys(&sys.path().join("none")));
    }
}

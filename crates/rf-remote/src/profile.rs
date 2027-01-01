//! A connection as a person set it up: which server, who signs in, and what was agreed to about it. It
//! has no secret in it, and its `Debug` tells neither the server nor the user.

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rf_core::{Scheme, Secret, VPath};
use sha2::{Digest, Sha256};

/// Which connection a place is on: the authority of its address, `remote://<id>/…`. It is made up, so
/// an address that is written down somewhere (a tab, a favourite, a journal) names no server.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ProfileId(String);

impl ProfileId {
    /// A new one. It is random enough not to repeat, and no secret.
    pub fn generate() -> ProfileId {
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let mut hasher = RandomState::new().build_hasher();
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        hasher.write_u128(now.map_or(0, |now| now.as_nanos()));
        hasher.write_u32(std::process::id());
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        ProfileId(format!("{:016x}", hasher.finish()))
    }

    /// The id that is written `text`: sixteen small hex digits, and nothing else.
    pub fn parse(text: &str) -> Option<ProfileId> {
        let is_hex = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        (text.len() == 16 && text.bytes().all(is_hex)).then(|| ProfileId(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a server is spoken to with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Sftp,
    /// FTP that turns to TLS before anybody signs in.
    Ftps,
    Ftp,
    Dav {
        tls: bool,
    },
}

impl Service {
    /// The port such a server is at unless somebody moved it.
    pub const fn port(self) -> u16 {
        match self {
            Self::Sftp => 22,
            Self::Ftps | Self::Ftp => 21,
            Self::Dav { tls: true } => 443,
            Self::Dav { tls: false } => 80,
        }
    }

    /// Whether others on the way can read along, the password too.
    pub const fn is_plain(self) -> bool {
        matches!(self, Self::Ftp | Self::Dav { tls: false })
    }

    /// Its number in what a secret is tied to. They are kept with the secrets, so they never change.
    const fn number(self) -> u8 {
        match self {
            Self::Sftp => 1,
            Self::Ftps => 2,
            Self::Ftp => 3,
            Self::Dav { tls: true } => 4,
            Self::Dav { tls: false } => 5,
        }
    }
}

/// How a person signs in.
#[derive(Clone, PartialEq, Eq)]
pub enum Login {
    Password,
    /// With the key in this file, whose secret is its passphrase if it has one. Empty: it has to be
    /// chosen anew.
    KeyFile(PathBuf),
    /// Without a name of one's own.
    Guest,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Password => "Password",
            Self::KeyFile(_) => "KeyFile",
            Self::Guest => "Guest",
        })
    }
}

/// How the names of files are written on the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Names {
    /// As the server says, and else as its names look.
    #[default]
    Auto,
    Utf8,
    Cp949,
}

/// The SHA-256 of a server's key or certificate. It reads `SHA256:…`, as the programs of SSH show it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Print(pub [u8; 32]);

impl Print {
    /// The print that is written `text`, as its `Display` writes it.
    pub fn parse(text: &str) -> Option<Print> {
        let digits = text.strip_prefix("SHA256:")?.as_bytes();
        if digits.len() != 43 {
            return None;
        }
        let (mut bytes, mut at) = ([0; 32], 0);
        let (mut held, mut bits) = (0_u32, 0);
        for digit in digits {
            let value = BASE64.iter().position(|one| one == digit)?;
            held = held << 6 | u32::try_from(value).ok()?;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                bytes[at] = u8::try_from(held >> bits & 0xFF).ok()?;
                at += 1;
            }
        }
        // The last digit has two bits that say nothing. One print has one text.
        held.is_multiple_of(4).then_some(Print(bytes))
    }
}

pub(crate) const BASE64: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

impl fmt::Display for Print {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SHA256:")?;
        for three in self.0.chunks(3) {
            let all = three.iter().enumerate();
            let held = all.fold(0_usize, |held, (at, byte)| {
                held | usize::from(*byte) << (16 - 8 * at)
            });
            // Without the `=` at the end, as SSH writes it.
            for digit in 0..=three.len() {
                f.write_char(char::from(BASE64[held >> (18 - 6 * digit) & 63]))?;
            }
        }
        Ok(())
    }
}

/// Of a server as much as its host is, and so in no log.
impl fmt::Debug for Print {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Print")
    }
}

/// A connection as it is set up and kept.
#[derive(Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: ProfileId,
    /// What the person calls it.
    pub name: String,
    pub service: Service,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub login: Login,
    /// The folder that opens first: its names from the server's root on.
    pub start: Vec<String>,
    pub names: Names,
    /// The one key or certificate that is taken for the server's, when the person was asked about it.
    pub trusted: Option<Print>,
    /// Whether the person agreed to a connection that others can read.
    pub plain_agreed: bool,
    /// Whether it has connected from this computer. One that has not does not connect by itself.
    pub used: bool,
}

/// The id and the kind: a log tells neither where a person's files are nor who they are there.
impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("id", &self.id)
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl Profile {
    /// The address of the server's top folder.
    pub fn root(&self) -> VPath {
        root_of(&self.id)
    }

    /// What its secret is called in the store of secrets.
    pub fn secret_name(&self) -> String {
        format!("remote.{}", self.id)
    }

    /// What is stored: the secret behind a seal of the service, the host, the port, the user and the key
    /// file it is for. The seal is of one length whatever those are, as the store of Windows takes 2,560
    /// bytes, and it does not tell them to who looks in there.
    pub fn sealed(&self, secret: &Secret) -> Secret {
        let secret = secret.expose();
        // In one piece: what a text that grows leaves behind is not wiped.
        let mut text = String::with_capacity(SEAL + secret.len());
        text.push_str(&self.seal());
        text.push_str(secret);
        Secret::new(text)
    }

    /// The secret in `stored`, when it is for this very server and user. So the password of one server
    /// does not go to another, whatever became of the profile or of the file it is kept in.
    pub fn opened(&self, stored: &Secret) -> Option<Secret> {
        let secret = stored.expose().strip_prefix(&self.seal())?;
        Some(Secret::new(secret.to_owned()))
    }

    /// Takes back what was agreed to for `old`, which this was before it was edited: another service,
    /// host or port is another server, of which neither the print nor the consent nor an earlier
    /// connection says anything. `true` when the secret of `old` is none for this one, as with another
    /// user or key file too.
    pub fn changed_from(&mut self, old: &Profile) -> bool {
        if !self.is_server_of(old) {
            self.trusted = None;
            self.plain_agreed = false;
            self.used = false;
        }
        self.seal() != old.seal()
    }

    fn is_server_of(&self, other: &Profile) -> bool {
        self.service == other.service
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
    }

    /// Whether what is connected to for `other` is what would be connected to for this.
    pub(crate) fn connects_like(&self, other: &Profile) -> bool {
        self.seal() == other.seal() && self.names == other.names
    }

    /// The bytes that tell whom a secret is for, in hex, and a line break.
    fn seal(&self) -> String {
        let mut hasher = Sha256::new();
        let mut part = |bytes: &[u8]| {
            // With its length: two parts never read as two others.
            hasher.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
            hasher.update(bytes);
        };
        part(&[self.service.number()]);
        part(self.host.to_ascii_lowercase().as_bytes());
        part(&self.port.to_le_bytes());
        part(self.user.as_bytes());
        match &self.login {
            Login::Password => part(b"password"),
            Login::KeyFile(path) => {
                part(b"key");
                part(path.as_os_str().as_encoded_bytes());
            }
            Login::Guest => part(b"guest"),
        }
        let mut text = String::with_capacity(SEAL);
        for byte in hasher.finalize() {
            let _ = write!(text, "{byte:02x}");
        }
        text.push('\n');
        text
    }
}

/// The length of a seal: a SHA-256 in hex, and a line break.
const SEAL: usize = 65;

/// The top folder of the connection `id`.
pub(crate) fn root_of(id: &ProfileId) -> VPath {
    match VPath::new(Scheme::Remote, id.as_str(), &[]) {
        Ok(root) => root,
        // Hex digits are an authority, and there is no name in it that could be refused.
        Err(_) => unreachable!("an id is an authority"),
    }
}

/// The connection that `path` is on. `None` for a path that is on no server, or names none that could be.
pub fn id_of(path: &VPath) -> Option<ProfileId> {
    if path.scheme() != Scheme::Remote {
        return None;
    }
    ProfileId::parse(path.authority()?)
}

/// The profiles of a backup, as new ones, and which id of the file is which one here now.
///
/// What came with a file is somebody else's word. So none of them trusts a print or a connection in the
/// clear, none names a key file (whose path may lead to a server by itself), and none connects before a
/// person asks it to. One that is here already, by its service, host, port and user, is not made again:
/// its id leads to the one that is here.
pub fn imported(
    file: &[Profile],
    here: &[Profile],
) -> (Vec<Profile>, HashMap<ProfileId, ProfileId>) {
    let (mut new, mut became) = (Vec::new(), HashMap::new());
    for theirs in file {
        let ours = here
            .iter()
            .find(|ours| ours.is_server_of(theirs) && ours.user == theirs.user);
        let id = ours.map_or_else(ProfileId::generate, |ours| ours.id.clone());
        if ours.is_none() {
            new.push(Profile {
                id: id.clone(),
                login: match theirs.login {
                    Login::KeyFile(_) => Login::KeyFile(PathBuf::new()),
                    ref login => login.clone(),
                },
                trusted: None,
                plain_agreed: false,
                used: false,
                ..theirs.clone()
            });
        }
        became.insert(theirs.id.clone(), id);
    }
    (new, became)
}

/// What somebody typed or pasted as the address of a server.
#[derive(Clone, PartialEq, Eq)]
pub enum Typed {
    Server(Draft),
    /// A network folder of the system's: `\\server\share`. It needs no connection of the app's.
    Share(String),
    Nonsense,
}

impl fmt::Debug for Typed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(draft) => draft.fmt(f),
            Self::Share(_) => f.write_str("Share"),
            Self::Nonsense => f.write_str("Nonsense"),
        }
    }
}

/// The parts of a typed address. A password in it is left out: it was on the screen and in the
/// clipboard, and it is not handed on from there.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub service: Service,
    pub host: String,
    pub port: u16,
    /// Empty when the address has none.
    pub user: String,
    pub start: Vec<String>,
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Draft")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

/// Takes an address apart: `sftp://user@host:22/folder`, or a part of that. One without a scheme is for
/// `service`, or for SFTP when that is not chosen yet; one with a scheme says it itself.
pub fn read_address(text: &str, service: Option<Service>) -> Typed {
    let text = text.trim();
    if let Some(share) = text.strip_prefix(r"\\") {
        return share_of(share, false);
    }
    let (service, rest, is_escaped) = match text.split_once("://") {
        Some((scheme, rest)) => {
            if scheme.eq_ignore_ascii_case("smb") {
                return share_of(rest, true);
            }
            let Some(service) = service_of(scheme) else {
                return Typed::Nonsense;
            };
            (service, rest, true)
        }
        None => (service.unwrap_or(Service::Sftp), text, false),
    };
    let rest = match service {
        // A web address may go on with what is no folder.
        Service::Dav { .. } if is_escaped => rest.split(['?', '#']).next().unwrap_or(rest),
        _ => rest,
    };
    draft(service, rest, is_escaped).map_or(Typed::Nonsense, Typed::Server)
}

fn service_of(scheme: &str) -> Option<Service> {
    Some(match scheme.to_ascii_lowercase().as_str() {
        "sftp" | "ssh" => Service::Sftp,
        "ftps" | "ftpes" => Service::Ftps,
        "ftp" => Service::Ftp,
        "https" | "davs" | "webdavs" => Service::Dav { tls: true },
        "http" | "dav" | "webdav" => Service::Dav { tls: false },
        _ => return None,
    })
}

/// The network folder that `rest` is the address of: what comes after `\\`, or after `smb://` in an address
/// with a scheme (`is_url`), where a `%20` is a space.
fn share_of(rest: &str, is_url: bool) -> Typed {
    let separator = if is_url { '/' } else { '\\' };
    let (mut host, folders) = rest.split_once(separator).unwrap_or((rest, ""));
    let names = folders.split(separator).filter(|name| !name.is_empty());
    let names: Vec<String> = if is_url {
        // `smb://user@server/share`: the system asks who it is for. The other form keeps what it has there:
        // Windows writes a folder of the web as `\\server@SSL@5006\DavWWWRoot\folder`.
        host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        names.map(unescaped).collect()
    } else {
        names.map(str::to_owned).collect()
    };
    let is_no_name = |name: &String| name.contains(['/', '\\', '\0']);
    if host.is_empty() || host.contains('\0') || names.is_empty() || names.iter().any(is_no_name) {
        return Typed::Nonsense;
    }
    Typed::Share(format!(r"\\{host}\{}", names.join(r"\")))
}

/// The parts of `rest`, an address without its scheme. `None` when it is none. In one with a scheme
/// (`is_escaped`) a `%20` is a space.
fn draft(service: Service, rest: &str, is_escaped: bool) -> Option<Draft> {
    let plain = |text: &str| {
        if is_escaped {
            unescaped(text)
        } else {
            text.to_owned()
        }
    };
    let (place, folders) = rest.split_once('/').unwrap_or((rest, ""));
    // The last one: a password may have an `@` in it that nobody escaped.
    let (signed, place) = place.rsplit_once('@').unwrap_or(("", place));
    let user = plain(signed.split(':').next().unwrap_or(""));
    let (host, port) = host_and_port(place)?;
    let mut start = Vec::new();
    for name in folders.split('/').map(plain) {
        match name.as_str() {
            "" | "." => {}
            ".." => drop(start.pop()),
            name if name.contains(['/', '\0']) => return None,
            _ => start.push(name),
        }
    }
    if user.contains(char::is_control) {
        return None;
    }
    Some(Draft {
        service,
        host,
        port: port.unwrap_or(service.port()),
        user,
        start,
    })
}

/// The host and the port of `place`. An address of IPv6 has colons of its own: with a port it is in
/// brackets, which are no part of it.
fn host_and_port(place: &str) -> Option<(String, Option<u16>)> {
    let (host, port) = if let Some(rest) = place.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port) => port,
            None if after.is_empty() => "",
            None => return None,
        };
        (is_ipv6(host).then_some(host)?, port)
    } else if is_ipv6(place) {
        (place, "")
    } else {
        let (host, port) = place.split_once(':').unwrap_or((place, ""));
        let is_name = !host.is_empty()
            && !host.starts_with('-')
            && host
                .chars()
                .all(|one| one.is_alphanumeric() || matches!(one, '-' | '.' | '_'));
        (is_name.then_some(host)?, port)
    };
    let port = match port {
        "" => None,
        port => Some(port.parse().ok().filter(|port| *port != 0)?),
    };
    Some((host.to_ascii_lowercase(), port))
}

/// Whether `host` is an address of IPv6, which may name the network it is in (`fe80::1%en0`).
fn is_ipv6(host: &str) -> bool {
    let (address, zone) = host.split_once('%').unwrap_or((host, ""));
    address.parse::<std::net::Ipv6Addr>().is_ok() && zone.chars().all(char::is_alphanumeric)
}

/// `text` with each `%20` as what it stands for. What is no such thing stays, as does a name that would
/// be no text.
fn unescaped(text: &str) -> String {
    let (mut bytes, mut rest) = (Vec::with_capacity(text.len()), text.as_bytes());
    while let Some((first, after)) = rest.split_first() {
        let hex = |byte: u8| {
            char::from(byte)
                .to_digit(16)
                .and_then(|one| u8::try_from(one).ok())
        };
        let escaped = match after {
            [high, low, ..] if *first == b'%' => hex(*high).zip(hex(*low)),
            _ => None,
        };
        if let Some((high, low)) = escaped {
            bytes.push(high << 4 | low);
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `printf 'the key of a server' | openssl dgst -sha256 -binary | base64`
    const KEY: &[u8] = b"the key of a server";

    fn profile() -> Profile {
        Profile {
            id: ProfileId::parse("0123456789abcdef").unwrap(),
            name: "the school".into(),
            service: Service::Sftp,
            host: "nas.example.com".into(),
            port: 22,
            user: "teacher".into(),
            login: Login::Password,
            start: vec!["lessons".into()],
            names: Names::Auto,
            trusted: Some(Print([7; 32])),
            plain_agreed: true,
            used: true,
        }
    }

    fn secret(text: &str) -> Secret {
        Secret::new(text.to_owned())
    }

    fn server(text: &str, service: Option<Service>) -> Draft {
        match read_address(text, service) {
            Typed::Server(draft) => draft,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn an_id_is_sixteen_hex_digits() {
        let (one, two) = (ProfileId::generate(), ProfileId::generate());
        assert_ne!(one, two);
        assert_eq!(ProfileId::parse(one.as_str()), Some(one));
        for other in [
            "",
            "0123",
            "0123456789ABCDEF",
            "0123456789abcdeg",
            "../../etc/passwd",
        ] {
            assert_eq!(ProfileId::parse(other), None, "{other}");
        }
        let root = profile().root();
        assert_eq!(root.to_uri(), "remote://0123456789abcdef");
        let below = root.join("a").unwrap();
        assert_eq!(id_of(&below), Some(profile().id));
        assert_eq!(id_of(&VPath::parse("remote://nas/a").unwrap()), None);
        assert_eq!(id_of(&VPath::parse("shell://trash").unwrap()), None);
        assert_eq!(profile().secret_name(), "remote.0123456789abcdef");
    }

    #[test]
    fn a_profile_shows_no_host_in_debug() {
        let mut profile = profile();
        profile.login = Login::KeyFile("/home/teacher/.ssh/id".into());
        let typed = read_address("sftp://teacher@nas.example.com/lessons", None);
        let share = read_address(r"\\nas.example.com\lessons", None);
        for shown in [
            format!("{profile:?}"),
            format!("{profile:#?}"),
            format!("{:?} {:?}", profile.login, profile.trusted),
            format!("{typed:?} {share:?}"),
        ] {
            for word in [
                "nas", "teacher", "school", "lessons", "id_", "ssh", "SHA256",
            ] {
                assert!(!shown.contains(word), "{shown}");
            }
        }
        assert!(format!("{profile:?}").contains("0123456789abcdef"));
        assert!(format!("{profile:?}").contains("Sftp"));
    }

    #[test]
    fn an_address_is_split() {
        let ftp = Some(Service::Ftp);
        let dav = Service::Dav { tls: true };
        for (text, service, want) in [
            ("nas", None, (Service::Sftp, "nas", 22, "", &[][..])),
            (
                " nas.example.com ",
                ftp,
                (Service::Ftp, "nas.example.com", 21, "", &[]),
            ),
            ("NAS:2222", None, (Service::Sftp, "nas", 2222, "", &[])),
            ("nas:", None, (Service::Sftp, "nas", 22, "", &[])),
            (
                "me@nas/a b/c",
                None,
                (Service::Sftp, "nas", 22, "me", &["a b", "c"]),
            ),
            // A scheme says more than what was chosen before the address was pasted.
            (
                "sftp://u@h:22/dir",
                ftp,
                (Service::Sftp, "h", 22, "u", &["dir"]),
            ),
            ("SFTP://h", ftp, (Service::Sftp, "h", 22, "", &[])),
            ("ftps://h", None, (Service::Ftps, "h", 21, "", &[])),
            (
                "ftp://h//a/./b/../c/",
                None,
                (Service::Ftp, "h", 21, "", &["a", "c"]),
            ),
            (
                "https://nas:5006/home?x=/y#z",
                None,
                (dav, "nas", 5006, "", &["home"]),
            ),
            (
                "http://nas",
                None,
                (Service::Dav { tls: false }, "nas", 80, "", &[]),
            ),
            ("[::1]:2222", None, (Service::Sftp, "::1", 2222, "", &[])),
            (
                "sftp://me@[fe80::1%en0]/a",
                None,
                (Service::Sftp, "fe80::1%en0", 22, "me", &["a"]),
            ),
            ("::1", None, (Service::Sftp, "::1", 22, "", &[])),
            (
                "sftp://h/수업/1학기",
                None,
                (Service::Sftp, "h", 22, "", &["수업", "1학기"]),
            ),
            (
                "sftp://h/%EC%88%98%EC%97%85/100%25",
                None,
                (Service::Sftp, "h", 22, "", &["수업", "100%"]),
            ),
            // Without a scheme it is what was typed, and no text is made of bytes that are none.
            ("h/100%25", None, (Service::Sftp, "h", 22, "", &["100%25"])),
            (
                "sftp://h/%FF%zz",
                None,
                (Service::Sftp, "h", 22, "", &["%FF%zz"]),
            ),
            (
                "sftp://a%40school.kr@h",
                None,
                (Service::Sftp, "h", 22, "a@school.kr", &[]),
            ),
            (
                "sftp://h/a#b?c",
                None,
                (Service::Sftp, "h", 22, "", &["a#b?c"]),
            ),
        ] {
            let draft = server(text, service);
            let start: Vec<&str> = draft.start.iter().map(String::as_str).collect();
            let got = (
                draft.service,
                draft.host.as_str(),
                draft.port,
                draft.user.as_str(),
            );
            assert_eq!(got, (want.0, want.1, want.2, want.3), "{text}");
            assert_eq!(start, want.4, "{text}");
        }
        // Nobody before the `@` is nobody.
        assert_eq!(server("@nas", None).user, "");
    }

    #[test]
    fn what_is_no_address_is_none() {
        for text in [
            "",
            "   ",
            "sftp://",
            "user@",
            "nas:0",
            "nas:70000",
            "nas:ssh",
            "a b",
            "[::1",
            "[::1]2222",
            "[nas]:22",
            "gopher://nas",
            "file:///etc",
            "nas\0",
            "-oProxyCommand=x",
            "sftp://h/a%2Fb",
            "sftp://h/%00",
            "sftp://a%0D%0Ab@h",
            "https://nas:5006:1/",
        ] {
            assert_eq!(read_address(text, None), Typed::Nonsense, "{text:?}");
        }
    }

    #[test]
    fn a_password_in_an_address_is_left_out() {
        for text in [
            "sftp://anna:hunter2@h/dir",
            "anna:hunter2@h/dir",
            "ftp://anna:p@hunter2@h/dir",
            "https://anna:hunter2:x@h:5006/dir",
            "sftp://anna:hunter2%40@h/dir",
        ] {
            let draft = server(text, None);
            assert_eq!(
                (draft.user.as_str(), draft.host.as_str()),
                ("anna", "h"),
                "{text}"
            );
            assert_eq!(draft.start, ["dir"], "{text}");
            let all = format!("{draft:?} {} {} {:?}", draft.user, draft.host, draft.start);
            assert!(!all.contains("hunter2"), "{all}");
        }
        // Nor where the address is none, or is a share's.
        let typed = read_address("sftp://anna:hunter2/x@h:hunter2", None);
        assert!(!format!("{typed:?}").contains("hunter2"));
        let Typed::Share(share) = read_address("smb://anna:hunter2@nas/home", None) else {
            panic!("a share");
        };
        assert_eq!(share, r"\\nas\home");
    }

    #[test]
    fn a_share_is_no_server() {
        for (text, share) in [
            (r"\\nas\home", r"\\nas\home"),
            (r"\\nas\home\수업\", r"\\nas\home\수업"),
            ("smb://nas/home/a", r"\\nas\home\a"),
            // As macOS copies it.
            ("smb://nas/My%20Share/a", r"\\nas\My Share\a"),
            ("smb://me@nas/%EC%88%98%EC%97%85/100%25", r"\\nas\수업\100%"),
            // What was typed as a path has nothing in it that stands for something else.
            (r"\\nas\My%20Share", r"\\nas\My%20Share"),
            // How Windows writes a folder of the web.
            (
                r"\\nas@SSL@5006\DavWWWRoot\home",
                r"\\nas@SSL@5006\DavWWWRoot\home",
            ),
            (r"\\nas@SSL\DavWWWRoot\home", r"\\nas@SSL\DavWWWRoot\home"),
        ] {
            assert_eq!(
                read_address(text, None),
                Typed::Share(share.into()),
                "{text}"
            );
        }
        for text in [
            r"\\",
            r"\\nas",
            r"\\nas\",
            r"\\\home",
            "smb://nas",
            "smb://me@/home",
            // These would be other folders.
            "smb://nas/a%2Fb",
            "smb://nas/a%5Cb",
            "smb://nas/a%00",
        ] {
            assert_eq!(read_address(text, None), Typed::Nonsense, "{text}");
        }
    }

    #[test]
    fn a_print_reads_as_ssh_shows_it() {
        let print = Print(Sha256::digest(KEY).into());
        let text = "SHA256:eLriXo16kDDIRtfyV09eIbDkZeiFsdKfMz1aMHlgoIY";
        assert_eq!(print.to_string().len(), text.len());
        assert_eq!(print.to_string(), text);
        assert_eq!(Print::parse(&print.to_string()), Some(print));
        for bytes in [[0; 32], [255; 32]] {
            assert_eq!(Print::parse(&Print(bytes).to_string()), Some(Print(bytes)));
        }
        assert_eq!(
            Print([0; 32]).to_string(),
            format!("SHA256:{}", "A".repeat(43))
        );
        let long = "A".repeat(43);
        for other in [
            String::new(),
            long.clone(),
            format!("MD5:{long}"),
            format!("SHA256:{long}="),
            format!("SHA256:{}", "A".repeat(42)),
            format!("SHA256:{}!", "A".repeat(42)),
            // Two bits that no print has.
            format!("SHA256:{}B", "A".repeat(42)),
        ] {
            assert_eq!(Print::parse(&other), None, "{other}");
        }
    }

    #[test]
    fn a_password_does_not_follow_a_changed_host() {
        // What is changed, whether it is another server, and whether it needs another secret.
        type Change = (fn(&mut Profile), bool, bool);

        let old = profile();
        let stored = old.sealed(&secret("hunter2"));
        assert_eq!(old.opened(&stored).unwrap().expose(), "hunter2");
        assert!(!stored.expose().contains("nas"), "nor does it tell where");

        let changes: [Change; 9] = [
            (|it| it.service = Service::Ftps, true, true),
            (|it| it.host = "nas2.example.com".into(), true, true),
            (|it| it.port = 2222, true, true),
            (|it| it.user = "pupil".into(), false, true),
            (|it| it.login = Login::KeyFile("/a/key".into()), false, true),
            (|it| it.host = "NAS.example.com".into(), false, false),
            (|it| it.name = "home".into(), false, false),
            (|it| it.start.clear(), false, false),
            (|it| it.names = Names::Cp949, false, false),
        ];
        for (at, (change, is_another, needs_another)) in changes.into_iter().enumerate() {
            let mut new = old.clone();
            change(&mut new);
            assert_eq!(new.opened(&stored).is_none(), needs_another, "{at}");
            assert_eq!(new.changed_from(&old), needs_another, "{at}");
            let kept = (new.trusted.is_some(), new.plain_agreed, new.used);
            assert_eq!(kept, (!is_another, !is_another, !is_another), "{at}");
        }
        // Another key file is another passphrase.
        let (mut one, mut two) = (old.clone(), old);
        one.login = Login::KeyFile("/a/key".into());
        two.login = Login::KeyFile("/b/key".into());
        assert!(two.opened(&one.sealed(&secret("x"))).is_none());
        // What is not sealed is nobody's, and parts do not run into each other.
        assert!(one.opened(&secret("hunter2")).is_none());
        (one.host, one.user) = ("ab".into(), "c".into());
        (two.host, two.user) = ("a".into(), "bc".into());
        two.login = one.login.clone();
        assert!(two.opened(&one.sealed(&secret("x"))).is_none());
    }

    #[test]
    fn an_imported_profile_trusts_nothing() {
        let here = Profile {
            id: ProfileId::generate(),
            ..profile()
        };
        let (mut known, mut other, mut with_key) = (profile(), profile(), profile());
        known.id = ProfileId::parse("aaaaaaaaaaaaaaaa").unwrap();
        known.host = "NAS.example.com".into();
        other.id = ProfileId::parse("bbbbbbbbbbbbbbbb").unwrap();
        other.user = "pupil".into();
        with_key.id = ProfileId::parse("cccccccccccccccc").unwrap();
        with_key.host = "elsewhere".into();
        with_key.login = Login::KeyFile(r"\\evil\share\key".into());

        let file = [known.clone(), other.clone(), with_key.clone()];
        let (new, became) = imported(&file, std::slice::from_ref(&here));
        assert_eq!(new.len(), 2);
        for (new, theirs) in new.iter().zip([&other, &with_key]) {
            assert_ne!(new.id, theirs.id);
            assert_eq!(became[&theirs.id], new.id);
            assert_eq!(
                (&new.host, &new.user, &new.name),
                (&theirs.host, &theirs.user, &theirs.name)
            );
            assert_eq!(
                (new.trusted, new.plain_agreed, new.used),
                (None, false, false)
            );
        }
        assert_eq!(new[0].login, Login::Password);
        assert_eq!(new[1].login, Login::KeyFile(PathBuf::new()));
        assert_eq!(became[&known.id], here.id, "it is here already");
        assert_eq!(became.len(), 3);
    }
}

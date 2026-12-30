//! The icons of the desktop's theme (GNOME's on Ubuntu): what a name tells of a file by the shared MIME
//! database, and the file of the icon theme that has the icon for it. Both are the freedesktop
//! specifications', of which this follows what a name and a size need.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{Icon, IconKind};

/// For so long what was read of the desktop is taken to be so still.
const KNOWN_FOR: Duration = Duration::from_secs(5);

/// The most themes that one is made of: they name one another.
const MOST_THEMES: usize = 16;

/// The icons of a file whose type has none in any theme.
const ANY_FILE: [&str; 2] = ["unknown", "text-x-generic"];

/// The most that is read of a launcher (`.desktop`).
const LONGEST_LAUNCHER: u64 = 256 * 1024;

pub(super) fn kind_icon(kind: &IconKind, size: u32) -> Icon {
    desktop().kind_icon(kind, size)
}

pub(super) fn item_icon(path: &Path, size: u32) -> Icon {
    let desktop = desktop();
    let Ok(about) = fs::symlink_metadata(path) else {
        return Icon::None;
    };
    if about.is_symlink() {
        // It shows as what it leads to.
        let Ok(target) = fs::canonicalize(path) else {
            return Icon::None;
        };
        return match desktop.item_icon(&target, target.is_dir(), size) {
            Icon::None => {
                let name = target.file_name().unwrap_or_default();
                desktop.kind_icon(&IconKind::of(name, target.is_dir()), size)
            }
            own => own,
        };
    }
    desktop.item_icon(path, about.is_dir(), size)
}

pub(super) fn own_icons(kind: &IconKind) -> bool {
    match kind {
        IconKind::Folder => true,
        IconKind::File(extension) => extension.as_deref() == Some("desktop"),
    }
}

/// What the desktop has, read anew when that was a while ago: the user may have chosen another theme.
fn desktop() -> Arc<Desktop> {
    static LAST: Mutex<Option<(Instant, Arc<Desktop>)>> = Mutex::new(None);
    // Whole data: nothing is changed while it is held but by putting in a new one.
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((when, desktop)) = last.as_ref()
        && when.elapsed() < KNOWN_FOR
    {
        return Arc::clone(desktop);
    }
    let desktop = Arc::new(Desktop::of_the_system());
    *last = Some((Instant::now(), Arc::clone(&desktop)));
    desktop
}

/// What the user and the system keep for the programs of the desktop.
#[derive(Debug, Default)]
struct Desktop {
    mimes: Mimes,
    /// The folders that hold themes, those of the user first.
    places: Vec<PathBuf>,
    /// The theme, and those it leads on to.
    themes: Vec<Theme>,
    /// Where programs without a theme put their icons.
    loose: Vec<PathBuf>,
    /// The folders that have an icon of their own, with its name.
    folders: Vec<(PathBuf, &'static str)>,
}

impl Desktop {
    fn of_the_system() -> Desktop {
        let home = dirs::home_dir();
        let data: Vec<PathBuf> = dirs::data_dir()
            .into_iter()
            .chain(
                std::env::var_os("XDG_DATA_DIRS")
                    .filter(|dirs| !dirs.is_empty())
                    .map(|dirs| std::env::split_paths(&dirs).collect::<Vec<_>>())
                    .unwrap_or_default(),
            )
            .chain(["/usr/local/share".into(), "/usr/share".into()])
            .collect();
        let mut places: Vec<PathBuf> = home.iter().map(|home| home.join(".icons")).collect();
        places.extend(data.iter().map(|data| data.join("icons")));
        dedup(&mut places);
        let pixmaps = data.iter().map(|data| data.join("pixmaps"));
        let mut loose: Vec<PathBuf> = places.iter().cloned().chain(pixmaps).collect();
        dedup(&mut loose);
        let mut mimes = Mimes::default();
        // What the user has goes over what the system has, so it is read last.
        for data in data.iter().rev() {
            mimes.read(&data.join("mime"));
        }
        let wanted = theme_of_the_user();
        let themes = wanted
            .iter()
            .map(String::as_str)
            .chain(["Yaru", "Adwaita"])
            .find(|name| Theme::read(name, &places).is_some());
        let folders = [
            (home, "user-home"),
            (dirs::desktop_dir(), "user-desktop"),
            (dirs::document_dir(), "folder-documents"),
            (dirs::download_dir(), "folder-download"),
            (dirs::picture_dir(), "folder-pictures"),
            (dirs::audio_dir(), "folder-music"),
            (dirs::video_dir(), "folder-videos"),
            (dirs::public_dir(), "folder-publicshare"),
            (dirs::template_dir(), "folder-templates"),
        ];
        Desktop {
            mimes,
            themes: themes.map_or_else(Vec::new, |name| chain(name, &places)),
            places,
            loose,
            folders: folders
                .into_iter()
                .filter_map(|(path, name)| Some((path?, name)))
                .collect(),
        }
    }

    fn kind_icon(&self, kind: &IconKind, size: u32) -> Icon {
        let found = match kind {
            IconKind::Folder => self.find(&["folder"], "Places", size),
            IconKind::File(extension) => {
                let names = self.mimes.icons(extension.as_deref());
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                // That of a disc is among the devices.
                let own = self.find(&names, "", size);
                own.or_else(|| self.find(&ANY_FILE, "MimeTypes", size))
            }
        };
        found.map_or(Icon::None, Icon::File)
    }

    fn item_icon(&self, path: &Path, is_folder: bool, size: u32) -> Icon {
        let found = if is_folder {
            let own = self.folders.iter().find(|(folder, _)| folder == path);
            match own {
                Some((_, name)) => self.find(&[name], "Places", size),
                None => drive(path).and_then(|name| self.find(&[name], "Devices", size)),
            }
        } else if path.extension() == Some(OsStr::new("desktop")) {
            launcher_icon(path).and_then(|icon| self.program_icon(&icon, size))
        } else {
            None
        };
        found.map_or(Icon::None, Icon::File)
    }

    /// The file of the icon that a launcher names `icon`: a file, or a name in the theme.
    fn program_icon(&self, icon: &str, size: u32) -> Option<PathBuf> {
        let path = Path::new(icon);
        if path.is_absolute() {
            return (is_picture(path) && path.is_file()).then(|| path.to_path_buf());
        }
        // Some name it with its extension, which is none of its name.
        let name = icon
            .strip_suffix(".png")
            .or_else(|| icon.strip_suffix(".svg"))
            .unwrap_or(icon);
        if name.is_empty() || name.contains('/') {
            return None;
        }
        self.find(&[name], "", size).or_else(|| {
            let files = self.loose.iter().flat_map(|folder| files(folder, name));
            files.into_iter().find(|file| file.is_file())
        })
    }

    /// The file of the first of the `names` that a theme has, in a folder of `context` (any: ""), of the
    /// size that is best for `size` pixels.
    fn find(&self, names: &[&str], context: &str, size: u32) -> Option<PathBuf> {
        self.themes.iter().find_map(|theme| {
            let mut folders: Vec<&ThemeFolder> = theme
                .folders
                .iter()
                .filter(|folder| context.is_empty() || folder.context == context)
                .collect();
            folders.sort_by_key(|folder| folder.unlike(size));
            names.iter().find_map(|name| {
                let places = folders.iter().flat_map(|folder| {
                    let places = self.places.iter();
                    places.map(|place| place.join(&theme.name).join(&folder.path))
                });
                let mut files = places.flat_map(|place| files(&place, name));
                files.find(|file| file.is_file())
            })
        })
    }
}

/// What the file of an icon called `name` in `folder` may be.
fn files(folder: &Path, name: &str) -> [PathBuf; 2] {
    [".png", ".svg"].map(|end| folder.join(format!("{name}{end}")))
}

fn is_picture(path: &Path) -> bool {
    let extension = path.extension().and_then(OsStr::to_str);
    extension.is_some_and(|ext| {
        ["png", "svg"]
            .iter()
            .any(|own| own.eq_ignore_ascii_case(ext))
    })
}

fn dedup(paths: &mut Vec<PathBuf>) {
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
}

/// The icon of the folder at `path` when it is the top one of a drive.
fn drive(path: &Path) -> Option<&'static str> {
    let Some(above) = path.parent() else {
        return Some("drive-harddisk");
    };
    // Where the desktop puts the drives that are plugged in, each user's in a folder of its own.
    let is_removable = ["/media", "/run/media"]
        .iter()
        .any(|media| above.parent() == Some(Path::new(media)) || above == Path::new(media));
    // Where people put one by hand.
    if !is_removable && above != Path::new("/mnt") {
        return None;
    }
    let (own, over) = (fs::metadata(path).ok()?, fs::metadata(above).ok()?);
    let icon = if is_removable {
        "drive-removable-media"
    } else {
        "drive-harddisk"
    };
    (own.dev() != over.dev()).then_some(icon)
}

/// What the launcher at `path` names as its icon.
fn launcher_icon(path: &Path) -> Option<String> {
    // Opening a pipe would wait for somebody who writes to it.
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(LONGEST_LAUNCHER).read_to_end(&mut text).ok()?;
    let text = String::from_utf8_lossy(&text);
    let (_, lines) = sections(&text).find(|(head, _)| *head == "Desktop Entry")?;
    let icon = lines.iter().find(|(key, _)| *key == "Icon")?.1;
    (!icon.is_empty()).then(|| icon.to_owned())
}

/// The sections of a file such as `index.theme`: each head with the keys and values below it.
fn sections(text: &str) -> impl Iterator<Item = (&str, Vec<(&str, &str)>)> {
    let mut lines = text.lines().map(str::trim).peekable();
    std::iter::from_fn(move || {
        let head = lines.find_map(|line| line.strip_prefix('[')?.strip_suffix(']'))?;
        let mut pairs = Vec::new();
        while let Some(line) = lines.next_if(|line| !line.starts_with('[')) {
            if let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) {
                pairs.push((key.trim(), value.trim()));
            }
        }
        Some((head, pairs))
    })
}

/// The name of the icon theme that the user chose, as the desktop or a file of GTK's says it.
fn theme_of_the_user() -> Option<String> {
    let told = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    if let Ok(told) = told
        && told.status.success()
        && let Some(name) = plain_name(&String::from_utf8_lossy(&told.stdout))
    {
        return Some(name);
    }
    let settings = dirs::config_dir()?;
    ["gtk-4.0", "gtk-3.0"].iter().find_map(|gtk| {
        let text = fs::read_to_string(settings.join(gtk).join("settings.ini")).ok()?;
        let named = sections(&text)
            .flat_map(|(_, lines)| lines)
            .find(|(key, _)| *key == "gtk-icon-theme-name")?;
        plain_name(named.1)
    })
}

/// A theme's name without quotes, when it can be that of a folder.
fn plain_name(text: &str) -> Option<String> {
    let name = text.trim().trim_matches(['\'', '"']);
    let is_name = !name.is_empty() && !name.contains('/') && !name.starts_with('.');
    is_name.then(|| name.to_owned())
}

/// What the shared MIME database says of the ends of names.
#[derive(Debug, Default)]
struct Mimes {
    /// The type of the files with an extension, and how much that weighs: of those that weigh the same,
    /// more when the database has the extension in lower case, as it is asked for here (`*.c` is not
    /// `*.C`).
    types: HashMap<String, ((u32, bool), String)>,
    /// The icon of a type that has one of another name, and the one of all types of its sort.
    icons: HashMap<String, String>,
    generic: HashMap<String, String>,
}

impl Mimes {
    /// Reads the database in `folder` over what is known: what weighs the same here goes before that.
    fn read(&mut self, folder: &Path) {
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap_or_default();
        let mut types: HashMap<String, ((u32, bool), String)> = HashMap::new();
        for line in read("globs2").lines() {
            let mut parts = line.split(':');
            let (Some(weight), Some(kind), Some(glob)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Ok(weight) = weight.parse::<u32>() else {
                continue;
            };
            let plain = |end: &&str| !end.is_empty() && !end.contains(['*', '?', '[', '.']);
            let Some(extension) = glob.strip_prefix("*.").filter(plain) else {
                continue;
            };
            let lower = extension.to_lowercase();
            let weight = (weight, lower == extension);
            // The first of those that weigh the same is the one the system takes.
            if types.get(&lower).is_none_or(|known| weight > known.0) {
                types.insert(lower, (weight, kind.to_owned()));
            }
        }
        for (extension, new) in types {
            let known = self.types.get(&extension);
            if known.is_none_or(|known| new.0 >= known.0) {
                self.types.insert(extension, new);
            }
        }
        for (name, icons) in [
            ("icons", &mut self.icons),
            ("generic-icons", &mut self.generic),
        ] {
            let text = read(name);
            icons.extend(
                text.lines()
                    .filter_map(|line| line.split_once(':'))
                    .map(|(kind, icon)| (kind.to_owned(), icon.to_owned())),
            );
        }
    }

    /// The names of the icons for a file with `extension`, the best first; none when nothing tells.
    fn icons(&self, extension: Option<&str>) -> Vec<String> {
        let mut names = Vec::new();
        let kind = extension.and_then(|extension| self.types.get(extension));
        if let Some((_, kind)) = kind {
            names.extend(self.icons.get(kind).cloned());
            names.push(kind.replace('/', "-"));
            names.extend(self.generic.get(kind).cloned());
            if let Some((sort, _)) = kind.split_once('/') {
                names.push(format!("{sort}-x-generic"));
            }
        } else if extension.is_some() {
            names.push("application-octet-stream".to_owned());
        }
        names
    }
}

/// An icon theme.
#[derive(Debug)]
struct Theme {
    name: String,
    folders: Vec<ThemeFolder>,
    inherits: Vec<String>,
}

/// A folder of a theme's icons of one size.
#[derive(Debug, PartialEq, Eq)]
struct ThemeFolder {
    path: String,
    context: String,
    /// The sizes in pixels that its icons are for.
    from: u32,
    to: u32,
    /// Those that they are drawn for.
    drawn: u32,
}

impl ThemeFolder {
    /// How far its icons are from what `size` pixels need: none for those that are for the size, then
    /// larger ones, which are drawn smaller, the smallest first, then smaller ones.
    fn unlike(&self, size: u32) -> (u8, u32) {
        if (self.from..=self.to).contains(&size) {
            (0, self.drawn.abs_diff(size))
        } else if self.from > size {
            (1, self.from - size)
        } else {
            (2, size - self.to)
        }
    }
}

impl Theme {
    /// The theme `name`, from the first of the `places` that describes it.
    fn read(name: &str, places: &[PathBuf]) -> Option<Theme> {
        let text = places.iter().find_map(|place| {
            let about = place.join(name).join("index.theme");
            fs::read_to_string(about).ok()
        })?;
        let mut inherits = Vec::new();
        let mut folders = Vec::new();
        for (head, lines) in sections(&text) {
            let get = |key: &str| lines.iter().find(|(own, _)| *own == key).map(|(_, v)| *v);
            if head == "Icon Theme" {
                let named = get("Inherits").unwrap_or_default().split(',');
                inherits = named.filter_map(plain_name).collect();
                continue;
            }
            let number = |key: &str| get(key).and_then(|text| text.parse::<u32>().ok());
            let Some(size) = number("Size").filter(|size| *size > 0) else {
                continue;
            };
            // A theme leads to no folder outside its own.
            if head.starts_with('/') || head.split('/').any(|part| part == "..") {
                continue;
            }
            let scale = number("Scale").unwrap_or(1).clamp(1, 8);
            let (from, to) = match get("Type") {
                Some("Fixed") => (size, size),
                Some("Scalable") => (
                    number("MinSize").unwrap_or(size),
                    number("MaxSize").unwrap_or(size),
                ),
                // Threshold, which one is that does not say.
                _ => {
                    let around = number("Threshold").unwrap_or(2);
                    (size.saturating_sub(around), size.saturating_add(around))
                }
            };
            folders.push(ThemeFolder {
                path: head.to_owned(),
                context: get("Context").unwrap_or_default().to_owned(),
                from: from.saturating_mul(scale),
                to: to.saturating_mul(scale),
                drawn: size.saturating_mul(scale),
            });
        }
        Some(Theme {
            name: name.to_owned(),
            folders,
            inherits,
        })
    }
}

/// The theme `name` and all that it leads on to, in the order in which an icon is looked for: each with
/// those that it leads on to before the next; `hicolor`, where the programs put theirs, last.
fn chain(name: &str, places: &[PathBuf]) -> Vec<Theme> {
    let mut themes: Vec<Theme> = Vec::new();
    let mut waiting = vec![name.to_owned()];
    while let Some(name) = waiting.pop() {
        let is_known = themes.iter().any(|theme| theme.name == name);
        if is_known || name == "hicolor" || themes.len() == MOST_THEMES {
            continue;
        }
        if let Some(theme) = Theme::read(&name, places) {
            waiting.extend(theme.inherits.iter().rev().cloned());
            themes.push(theme);
        }
    }
    // What a theme of the user's lacks, those of the system have.
    for name in ["Adwaita", "hicolor"] {
        if !themes.iter().any(|theme| theme.name == name) {
            themes.extend(Theme::read(name, places));
        }
    }
    themes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop with two themes: `Mine`, with pictures of 16 and 32 pixels, on top of `Base`, whose
    /// icons are drawings.
    fn desktop(root: &Path) -> Desktop {
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(
            "icons/Mine/index.theme",
            "[Icon Theme]\nName=Mine\nInherits=Base,Gone,Mine\n\
             [16/mimes]\nContext=MimeTypes\nSize=16\nType=Fixed\n\
             [32/mimes]\nContext=MimeTypes\nSize=16\nScale=2\nType=Fixed\n\
             [32/places]\nContext=Places\nSize=32\nType=Fixed\n\
             [../out]\nContext=Places\nSize=16\nType=Fixed\n",
        );
        write(
            "icons/Base/index.theme",
            "[Icon Theme]\nName=Base\n\
             [scalable/mimes]\nContext=MimeTypes\nSize=128\nMinSize=8\nMaxSize=512\nType=Scalable\n\
             [scalable/apps]\nContext=Applications\nSize=128\nMinSize=8\nMaxSize=512\nType=Scalable\n\
             [scalable/devices]\nContext=Devices\nSize=128\nMinSize=8\nMaxSize=512\nType=Scalable\n",
        );
        for icon in [
            "icons/Mine/16/mimes/application-pdf.png",
            "icons/Mine/32/mimes/application-pdf.png",
            "icons/Mine/32/mimes/text-x-generic.png",
            "icons/Mine/32/places/folder.png",
            "icons/Mine/32/places/folder-music.png",
            "icons/Base/scalable/mimes/image-x-generic.svg",
            "icons/Base/scalable/mimes/application-zip.svg",
            "icons/Base/scalable/mimes/x-office-document.svg",
            "icons/Base/scalable/apps/painter.svg",
            "icons/Base/scalable/devices/media-optical.svg",
            "loose/writer.png",
        ] {
            write(icon, "");
        }
        write(
            "mime/globs2",
            "# what a name tells\n50:application/pdf:*.pdf\n50:image/png:*.PNG\n60:application/zip:*.zip\n\
             50:application/x-other:*.zip\n50:application/msword:*.doc\n50:text/x-make:makefile\n\
             50:application/x-tar:*.tar.gz\nbad line\n50:text/x-odd:*.[ab]\n\
             50:text/x-c++src:*.C:cs\n50:text/x-c++src:*.C\n50:text/x-csrc:*.c:cs\n50:text/x-csrc:*.c\n\
             80:application/vnd.efi.iso:*.iso\n50:text/x-map:*.ts\n",
        );
        write(
            "mime/generic-icons",
            "application/msword:x-office-document\napplication/vnd.efi.iso:media-optical\n",
        );
        // What the user says goes before what the system does, unless that weighs more.
        write(
            "own/globs2",
            "50:text/x-typescript:*.ts\n50:text/x-own:*.iso\n",
        );
        let places = vec![root.join("icons")];
        let mut mimes = Mimes::default();
        mimes.read(&root.join("mime"));
        mimes.read(&root.join("own"));
        Desktop {
            mimes,
            themes: chain("Mine", &places),
            places,
            loose: vec![root.join("loose")],
            folders: vec![(root.join("노래"), "folder-music")],
        }
    }

    #[test]
    fn a_kind_has_the_icon_that_the_nearest_theme_has_for_its_type() {
        let root = tempfile::tempdir().unwrap();
        let desktop = desktop(root.path());
        let shows = |extension: Option<&str>, size, want: &str| {
            let kind = IconKind::File(extension.map(str::to_owned));
            let want = Icon::File(root.path().join("icons").join(want));
            assert_eq!(desktop.kind_icon(&kind, size), want, "{extension:?} {size}");
        };
        shows(Some("pdf"), 16, "Mine/16/mimes/application-pdf.png");
        // The next larger one, or the largest.
        shows(Some("pdf"), 20, "Mine/32/mimes/application-pdf.png");
        shows(Some("pdf"), 48, "Mine/32/mimes/application-pdf.png");
        // A drawing of the theme below, before the one that any file has.
        shows(Some("doc"), 16, "Base/scalable/mimes/x-office-document.svg");
        // That of a disc is no icon of a type.
        shows(Some("iso"), 16, "Base/scalable/devices/media-optical.svg");
        // A name that no type has, and none.
        shows(Some("없음"), 16, "Mine/32/mimes/text-x-generic.png");
        shows(None, 32, "Mine/32/mimes/text-x-generic.png");
        assert_eq!(
            desktop.kind_icon(&IconKind::Folder, 16),
            Icon::File(root.path().join("icons/Mine/32/places/folder.png"))
        );
    }

    #[test]
    fn the_type_of_an_extension_is_the_one_that_weighs_most() {
        let root = tempfile::tempdir().unwrap();
        let desktop = desktop(root.path());
        let first = |extension| desktop.mimes.icons(Some(extension)).swap_remove(0);
        assert_eq!(first("zip"), "application-zip");
        assert_eq!(first("png"), "image-png");
        assert_eq!(
            desktop.mimes.icons(Some("doc"))[..3],
            [
                "application-msword",
                "x-office-document",
                "application-x-generic"
            ]
        );
        assert_eq!(first("gz"), "application-octet-stream");
        assert_eq!(desktop.mimes.icons(None), Vec::<String>::new());
        // `*.C` is another language.
        assert_eq!(first("c"), "text-x-csrc");
        assert_eq!(first("ts"), "text-x-typescript", "the user's");
        assert_eq!(first("iso"), "application-vnd.efi.iso");
    }

    #[test]
    fn a_theme_is_followed_by_those_it_leads_on_to_before_the_next() {
        let root = tempfile::tempdir().unwrap();
        let theme = |name: &str, inherits: &str| {
            let folder = root.path().join(name);
            fs::create_dir_all(&folder).unwrap();
            let text = format!("[Icon Theme]\nName={name}\nInherits={inherits}\n");
            fs::write(folder.join("index.theme"), text).unwrap();
        };
        theme("Blue-dark", "Blue,Dark,Old,hicolor");
        theme("Blue", "Plain,Old");
        theme("Dark", "Plain");
        theme("Plain", "");
        theme("Old", "");
        theme("hicolor", "");
        let themes = chain("Blue-dark", &[root.path().to_path_buf()]);
        let names: Vec<_> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(
            names,
            ["Blue-dark", "Blue", "Plain", "Old", "Dark", "hicolor"]
        );
    }

    #[test]
    fn a_pipe_called_like_a_launcher_is_not_waited_for() {
        let root = tempfile::tempdir().unwrap();
        let pipe = root.path().join("p.desktop");
        let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        assert_eq!(launcher_icon(&pipe), None);
    }

    #[test]
    fn a_folder_of_the_user_and_a_launcher_have_their_own() {
        let root = tempfile::tempdir().unwrap();
        let desktop = desktop(root.path());
        let at = |path: &str| root.path().join(path);
        assert_eq!(
            desktop.item_icon(&at("노래"), true, 16),
            Icon::File(at("icons/Mine/32/places/folder-music.png"))
        );
        assert_eq!(desktop.item_icon(&at("icons"), true, 16), Icon::None);
        assert_eq!(
            desktop.item_icon(Path::new("/"), true, 16),
            Icon::None,
            "a drive, for which these themes have none"
        );

        let launcher = at("a.desktop");
        let own = at("icons/Mine/16/mimes/application-pdf.png");
        for (icon, want) in [
            ("painter", Some(at("icons/Base/scalable/apps/painter.svg"))),
            (
                "painter.svg",
                Some(at("icons/Base/scalable/apps/painter.svg")),
            ),
            ("writer", Some(at("loose/writer.png"))),
            (own.to_str().unwrap(), Some(own.clone())),
            ("/none/there.png", None),
            ("../out/there", None),
            ("unheard", None),
            ("", None),
        ] {
            let text = format!(
                "#!/usr/bin/env xdg-open\n[Desktop Entry]\nName=a\nIcon={icon}\n[Desktop Action b]\nIcon=writer\n"
            );
            fs::write(&launcher, text).unwrap();
            let want = want.map_or(Icon::None, Icon::File);
            assert_eq!(desktop.item_icon(&launcher, false, 16), want, "{icon}");
        }
        fs::write(&launcher, "Icon=writer\n").unwrap();
        assert_eq!(desktop.item_icon(&launcher, false, 16), Icon::None);
    }

    #[test]
    fn themes_that_name_one_another_are_read_once() {
        let root = tempfile::tempdir().unwrap();
        let desktop = desktop(root.path());
        let names: Vec<_> = desktop.themes.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Mine", "Base"]);
        assert!(
            desktop.themes[0]
                .folders
                .iter()
                .all(|folder| !folder.path.contains("..")),
        );
        assert_eq!(plain_name("'Yaru'\n").as_deref(), Some("Yaru"));
        assert_eq!(plain_name("../x"), None);
        assert_eq!(plain_name("''"), None);
    }
}

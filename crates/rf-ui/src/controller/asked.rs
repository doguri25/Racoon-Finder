//! What other programs ask of the app on macOS (MACX-01, 02, [`rf_platform::asked`]): folders and
//! files to open, items to show in their folders, and the window. Each place becomes a request
//! as a second start's ([`Controller::open_request`]), so that it opens where 보기 ▸ 설정 ▸
//! 밖에서 연 폴더 says and one that is gone is told of. Several at once open in a tab each
//! ([`AppState::open_asked_among`]), [`MOST_PLACES`] at most.
//!
//! [`AppState::open_asked_among`]: crate::state::AppState::open_asked_among

use std::io;
use std::path::{Path, PathBuf};

use rf_ipc::{OpenRequest, OpenTarget, Source};
use rf_platform::asked::{Asked, Listening, listen};

use super::{Controller, spawn_worker};
use crate::windows;

/// The most places that one ask of another program opens: a script, or a selection taken by
/// mistake, may name thousands.
pub const MOST_PLACES: usize = 20;

/// Hears what other programs ask of the app for as long as the [`Listening`] lives. What the app
/// was started for comes before its windows show their folders, and waits for them
/// ([`Controller::open_request`]). That the system asks the app to quit is heard for the app's life
/// ([`super::app_menu::may_end`]): without it the app ends without a question.
pub fn hear_others() -> io::Result<Listening> {
    let _ = rf_platform::desktop::ask_before_ending(super::app_menu::may_end);
    listen(|asked| {
        // Posted: the program that asks waits until this returns, and what the app was started for
        // comes while it is still starting. Once the loop has ended there is nothing to open in.
        let _ = slint::invoke_from_event_loop(move || {
            windows::with_active(|c| c.take_asked(asked));
        });
    })
}

/// The requests that open the items of `asked`, in its order. A folder of [`Asked::Open`]
/// (`is_folder`) opens; every other item shows in the folder that holds it, with the others of
/// that folder. A disk's root, which no folder holds, opens.
pub fn requests_of(asked: &Asked, is_folder: impl Fn(&Path) -> bool) -> Vec<OpenRequest> {
    let (items, open) = match asked {
        Asked::Open(items) => (items, true),
        Asked::Reveal(items) => (items, false),
        Asked::Show => return Vec::new(),
    };
    let mut requests: Vec<OpenRequest> = Vec::new();
    // Which request shows the items of a folder: a folder asked for by itself is not that one.
    let mut showing: Vec<(&Path, usize)> = Vec::new();
    for item in items {
        let holder = item.parent().filter(|_| !(open && is_folder(item)));
        let known = holder.and_then(|holder| showing.iter().find(|(folder, _)| *folder == holder));
        if let Some(&(_, at)) = known {
            requests[at].select.push(item.clone());
            continue;
        }
        if let Some(holder) = holder {
            showing.push((holder, requests.len()));
        }
        requests.push(OpenRequest {
            target: OpenTarget::Path(holder.unwrap_or(item).to_path_buf()),
            select: holder.map(|_| item.clone()).into_iter().collect(),
            source: Source::Start,
        });
    }
    requests
}

impl Controller {
    /// Another program asked for `asked`. Whether several items are folders is found out on a
    /// worker; a single one is looked at as every request's path is.
    fn take_asked(&self, asked: Asked) {
        match asked {
            // A click on the app's icon in the Dock: the system has brought the windows back as they
            // were, a viewer in front of this one too. Only when none is in sight does one show.
            Asked::Show if rf_platform::desktop::any_window_in_sight() => {}
            Asked::Show => self.show_asked(),
            Asked::Open(items) if items.len() > 1 => {
                spawn_worker(self.id, "rf-ui-asked", move || {
                    let asked = Asked::Open(items);
                    let requests = requests_of(&asked, |item| {
                        std::fs::metadata(item).is_ok_and(|about| about.is_dir())
                    });
                    windows::post_active(move |c| c.open_requests(requests));
                });
            }
            Asked::Open(items) => self.open_requests(items.into_iter().map(open_one).collect()),
            Asked::Reveal(_) => self.open_requests(requests_of(&asked, |_| false)),
        }
    }

    /// Opens the places of one ask, [`MOST_PLACES`] at most; the user is told of the others.
    pub(super) fn open_requests(&self, mut requests: Vec<OpenRequest>) {
        let left = requests.len().saturating_sub(MOST_PLACES);
        requests.truncate(MOST_PLACES);
        let among = requests.len() > 1;
        for request in requests {
            self.open_request_as(request, among);
        }
        if left > 0 {
            self.tell_left_out(left);
        }
    }
}

/// The request that opens `item`: a folder, or a file's folder.
fn open_one(item: PathBuf) -> OpenRequest {
    OpenRequest {
        target: OpenTarget::Path(item),
        select: Vec::new(),
        source: Source::Start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the last name of `item` has no dot: a folder of these tests.
    fn plain(item: &Path) -> bool {
        item.extension().is_none()
    }

    fn paths(items: &[&str]) -> Vec<PathBuf> {
        items.iter().map(PathBuf::from).collect()
    }

    /// The place and the selected items of each request.
    fn places(asked: &Asked) -> Vec<(PathBuf, Vec<PathBuf>)> {
        requests_of(asked, plain)
            .into_iter()
            .map(|request| {
                assert_eq!(request.source, Source::Start);
                match request.target {
                    OpenTarget::Path(path) => (path, request.select),
                    other => panic!("no path: {other:?}"),
                }
            })
            .collect()
    }

    fn place(folder: &str, select: &[&str]) -> (PathBuf, Vec<PathBuf>) {
        (PathBuf::from(folder), paths(select))
    }

    #[test]
    fn items_to_show_are_shown_together_in_the_folder_that_holds_them() {
        let asked = Asked::Reveal(paths(&["/a/1.txt", "/b/3.txt", "/a/2", "/a", "/"]));
        assert_eq!(
            places(&asked),
            [
                place("/a", &["/a/1.txt", "/a/2"]),
                place("/b", &["/b/3.txt"]),
                // The folder itself is shown where it is.
                place("/", &["/a"]),
                place("/", &[]),
            ]
        );
        assert_eq!(places(&Asked::Reveal(Vec::new())), []);
        assert_eq!(places(&Asked::Show), []);
    }

    #[test]
    fn folders_open_and_files_show_in_theirs() {
        let asked = Asked::Open(paths(&["/a", "/a/1.txt", "/a/in", "/a/2.txt", "/a/"]));
        assert_eq!(
            places(&asked),
            [
                place("/a", &[]),
                // Beside the tab of the same folder, which nobody asked to select anything in.
                place("/a", &["/a/1.txt", "/a/2.txt"]),
                place("/a/in", &[]),
                place("/a/", &[]),
            ]
        );
    }
}

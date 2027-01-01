//! Servers as folders: FTP, SFTP and `WebDAV` behind one provider, `remote://`.
//!
//! - [`profile`]: a connection as somebody has saved it.
//! - [`provider`]: the files of all servers, for panels and jobs.
//!
//! What a server says is taken for what a stranger says: a name can lead out of its folder, a list can have
//! no end, a file can be shorter than it was said to be, and "it did not work" can mean anything. None of
//! its words goes into an error or a log.

#![cfg_attr(
    not(all(feature = "dav", feature = "ftp", feature = "sftp")),
    allow(
        dead_code,
        reason = "no protocol alone uses all that is made for the three"
    )
)]

mod answers;
#[cfg(feature = "dav")]
mod dav;
#[cfg(feature = "dav")]
mod dav_line;
#[cfg(feature = "dav")]
mod dav_xml;
#[cfg(feature = "ftp")]
mod ftp;
#[cfg(feature = "ftp")]
mod ftp_known;
#[cfg(feature = "ftp")]
mod ftp_line;
#[cfg(feature = "ftp")]
mod ftp_list;
mod keeper;
mod names;
mod pool;
pub mod profile;
pub mod provider;
mod rename;
mod seen;
mod server;
mod session;
#[cfg(feature = "sftp")]
mod sftp;
mod stop;
mod streams;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
#[cfg(any(feature = "dav", feature = "ftp"))]
mod tls;
mod wait;
#[cfg(any(feature = "dav", feature = "ftp", feature = "sftp"))]
mod wire;
mod work;

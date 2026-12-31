//! Songs and videos, which an `FFmpeg` of this computer converts: a program of its own, which the app
//! does not bring along (`rf_platform::ffmpeg`).
//!
//! It is asked what is in the file, and which encoders it has. Then the ways to make what is wanted
//! ([`Try`]) are gone through until one works: programs differ in what they can do, and an encoder that
//! needs a chip is only known to work once it does.
//!
//! The file is not trusted, and a list of other files may be called `song.mp3`. So the program may read
//! files only ([`READS`]), and only of the kinds that hold sound and video themselves ([`HOLDS`]).

mod holds;
#[cfg(test)]
mod tests;
mod ways;

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rf_platform::ffmpeg::{self, Run};
use rf_preview::guarded;
use rf_preview::media::Way;
use rf_vfs::CancelToken;

use crate::work::Work;
use crate::{Made, NotMade, whole};
use holds::{Holds, read_holds, read_progress};
use ways::Try;

/// How the program may read what a file names: from this computer.
const READS: &str = "file,pipe";
/// The kinds of files it takes, as it calls them. Lists of other files are not among them.
const HOLDS: &str = "aac,ac3,aiff,amr,amrnb,amrwb,ape,asf,asf_o,avi,caf,dts,eac3,flac,flv,live_flv,\
                     loas,matroska,mov,mp3,mpc,mpc8,mpeg,mpegts,mpegvideo,ogg,wav,w64,wv";
/// The most pixels of one picture of a video: twice those of 8K.
const MOST_PIXELS: &str = "67108864";
/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How long the program may say nothing. It tells twice a second how far it is, but moves what a large
/// video begins with to its start at the end, which rewrites the file.
const SILENCE: Duration = Duration::from_mins(10);
/// How much of what it complains of is kept: of the start, where it says what is in a file, and of the
/// end, where it says why it stopped.
const START: usize = 512 * 1024;
const END: usize = 64 * 1024;
/// How much shorter than its source something may be: a second, or two parts of a hundred.
const SHORTER: (Duration, f64) = (Duration::from_secs(1), 0.02);

pub(crate) fn make(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let program = ffmpeg::find().ok_or(NotMade::NoProgram)?;
    let room = whole::room(work);
    make_with(&program, room, work)
}

/// The file of `work`, made by `program`, with no more than `room` bytes.
fn make_with(program: &Path, room: u64, work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let source = std::path::absolute(work.source())?;
    let mut file = rf_platform::open_regular_file(&source)?;
    let bytes = file.metadata()?.len();
    let tool = Tool {
        program,
        into: work.into,
        room,
        cancel: work.cancel,
        silence: SILENCE,
    };
    let mut holds = tool.holds(&source)?;
    // The program believes the size that such a file has, and not the one it says it has.
    if holds.format == "wav" && is_cut_off(&mut file, bytes)? {
        return Err(NotMade::Broken);
    }
    if holds.length.is_none() {
        let name = source.file_name().unwrap_or_default();
        let said = guarded(|| {
            rf_preview::media::media(&mut file, bytes, name, Way::Anywhere, work.cancel)
        });
        holds.length = said.and_then(|it| it.length);
        holds.is_guess = true;
    }
    drop(file);
    let (end, tries) = ways::tries(work.what, work.kind, &holds, bytes)?;
    let name = work.named(end);
    // The program works in another folder than this one.
    let to = std::path::absolute(work.place(&name))?;
    let job = Job {
        source: &source,
        to: &to,
        is_guess: holds.is_guess,
    };
    match first_that_works(&tool, &job, &tries, work.tell) {
        Ok(is_partial) => {
            let mut made = Made::new(to, name);
            made.is_partial = is_partial;
            Ok(vec![made])
        }
        Err(why) => {
            // Nothing may be there, and what is there is not whole.
            let _ = fs::remove_file(&to);
            Err(why)
        }
    }
}

/// Whether the WAV `file` of so many `bytes` says at its start that it is longer.
fn is_cut_off(file: &mut (impl Read + Seek), bytes: u64) -> io::Result<bool> {
    let mut start = [0; 8];
    file.seek(SeekFrom::Start(0))?;
    if bytes < 8 {
        return Ok(true);
    }
    file.read_exact(&mut start)?;
    let [b'R', b'I', b'F', b'F', size @ ..] = start else {
        return Ok(false);
    };
    // Who writes one that others hear at once does not know it yet.
    let size = u32::from_le_bytes(size);
    Ok(size != u32::MAX && u64::from(size) > bytes + bytes / 50)
}

/// What is to be made of what.
struct Job<'a> {
    source: &'a Path,
    to: &'a Path,
    /// Whether nobody knows for sure how long the source is.
    is_guess: bool,
}

/// Goes through `tries` until one makes the file of `job`, and tells whether that lacks something of
/// its source. What the program cannot do is passed by.
fn first_that_works(
    tool: &Tool<'_>,
    job: &Job<'_>,
    tries: &[Try],
    tell: &mut dyn FnMut(f32),
) -> Result<bool, NotMade> {
    let encoders = tool.encoders()?;
    let mut filters = Vec::new();
    if tries.iter().any(|one| !one.filters.is_empty()) {
        filters = tool.filters()?;
    }
    let has = |all: &[String], names: &[&str]| {
        let mut names = names.iter();
        names.all(|name| all.iter().any(|it| it == name))
    };
    let mut why = NotMade::NoCodec;
    let mut too_large_by = None;
    let mut told = 0.0_f32;
    for one in tries {
        if !has(&encoders, &one.encoders) || !has(&filters, one.filters) {
            continue;
        }
        // Another encoder makes no smaller file than one that works; that one may with fewer bits.
        if too_large_by.is_some_and(|it: &Vec<&str>| *it != one.encoders) {
            continue;
        }
        if one.bytes.is_some_and(|bytes| bytes >= tool.room) {
            return Err(NotMade::TooLarge);
        }
        let made = tool.convert(job, one, &mut |done| {
            told = told.max(done);
            tell(told);
        });
        let complains = match made {
            Ok(complains) => complains,
            Err(stop @ (NotMade::Cancelled | NotMade::Io { .. } | NotMade::TooMuch)) => {
                return Err(stop);
            }
            Err(other) => {
                why = other;
                continue;
            }
        };
        let bytes = fs::metadata(job.to).map_or(0, |it| it.len());
        if bytes >= tool.room {
            return Err(NotMade::TooLarge);
        }
        if bytes == 0 {
            why = NotMade::Broken;
        } else if one.most.is_some_and(|most| bytes > most) {
            why = NotMade::NotSmaller;
            too_large_by = Some(&one.encoders);
        } else {
            let is_partial = tool.lacks_some(job, one, complains)?;
            tell(1.0);
            return Ok(one.is_partial || is_partial);
        }
    }
    Err(why)
}

/// Reads the names of the list that the program tells of its encoders: ` V....D libx264  libx264 H.264`.
fn read_encoders(lines: &[String]) -> Vec<String> {
    let names = lines.iter().filter_map(|line| {
        let mut words = line.split_whitespace();
        let marks = words.next()?;
        let name = words.next()?;
        (marks.len() == 6 && name != "=").then(|| name.to_owned())
    });
    names.collect()
}

/// Reads the names of the list that it tells of its filters: ` ..C scale  V->V  Scale the picture`.
fn read_filters(lines: &[String]) -> Vec<String> {
    let names = lines.iter().filter_map(|line| {
        let mut words = line.split_whitespace().skip(1);
        let name = words.next()?;
        words.next()?.contains("->").then(|| name.to_owned())
    });
    names.collect()
}

/// Why it failed, from what it complained of.
fn why(text: &str) -> NotMade {
    let says = |what: &[&str]| what.iter().any(|it| text.contains(it));
    if says(&["No space left on device", "Disk quota exceeded"]) {
        io::Error::from(io::ErrorKind::StorageFull).into()
    } else if says(&[
        "Unknown encoder",
        "Encoder not found",
        "while opening encoder",
        "Unknown decoder",
        "Decoder not found",
        "Decoder (codec",
        "no decoder found",
        "Decoding requested, but no decoder",
        "Requested output format",
        "suitable output format",
    ]) {
        NotMade::NoCodec
    } else {
        NotMade::Broken
    }
}

/// An `FFmpeg` at work for one task.
struct Tool<'a> {
    program: &'a Path,
    /// The folder it works in: what it leaves behind is gone with that.
    into: &'a Path,
    /// How many bytes there is room for in it.
    room: u64,
    cancel: &'a CancelToken,
    silence: Duration,
}

impl Tool<'_> {
    /// What is in the file `source`.
    fn holds(&self, source: &Path) -> Result<Holds, NotMade> {
        self.holds_as(HOLDS, source)
    }

    /// The same, when it is of one of these `kinds`.
    fn holds_as(&self, kinds: &str, source: &Path) -> Result<Holds, NotMade> {
        let args = asks(source, kinds, &[]);
        // It has nothing to do, which it calls an error.
        let (_, text) = self.run(&args, &mut |_| {})?;
        let holds = read_holds(&text);
        if holds.sound.is_none() && holds.video.is_none() {
            return Err(why(&text));
        }
        Ok(holds)
    }

    fn encoders(&self) -> Result<Vec<String>, NotMade> {
        Ok(read_encoders(&self.list("-encoders")?))
    }

    fn filters(&self) -> Result<Vec<String>, NotMade> {
        Ok(read_filters(&self.list("-filters")?))
    }

    /// The lines of the list called `name` that it tells.
    fn list(&self, name: &str) -> Result<Vec<String>, NotMade> {
        let mut lines = Vec::new();
        let args = ["-hide_banner", "-nostdin", name].map(OsString::from);
        self.run(&args, &mut |line| lines.push(line.to_owned()))?;
        Ok(lines)
    }

    /// Whether what was made of `job` as `one` says lacks something of its source. When it is damaged
    /// the program leaves out what it cannot read, and says that all went well: it only `complains`.
    fn lacks_some(&self, job: &Job<'_>, one: &Try, complains: bool) -> Result<bool, NotMade> {
        let made = self.holds_as(&format!("{HOLDS},gif"), job.to)?;
        let is_short = one
            .length
            .zip(made.length)
            .is_some_and(|(wanted, got)| got + SHORTER.0.max(wanted.mul_f64(SHORTER.1)) < wanted);
        if !is_short || job.is_guess {
            return Ok(complains);
        }
        if complains || one.is_whole {
            return Err(NotMade::Broken);
        }
        // The sound of a video may be shorter than that, and nobody knows whether it was.
        Ok(true)
    }

    /// Makes the file of `job` as `one` says, and tells whether the program complained.
    fn convert(
        &self,
        job: &Job<'_>,
        one: &Try,
        tell: &mut dyn FnMut(f32),
    ) -> Result<bool, NotMade> {
        let args = converts(job.source, job.to, one, self.room);
        let mut last = 0.0;
        let (is_done, text) = self.run(&args, &mut |line| {
            if let Some((at, length)) = read_progress(line).zip(one.length) {
                last = at.div_duration_f32(length).clamp(0.0, 1.0);
            }
            // Told while it is silent too: the app ends a program that it hears nothing of, and does not
            // know that this one waits for another.
            tell(last);
        })?;
        if is_done {
            Ok(!text.trim().is_empty())
        } else {
            Err(why(&text))
        }
    }

    /// Runs the program to its end, and gives whether all went well and what it complained of. Each
    /// line it tells goes to `heard`, and an empty one every now and then while it says nothing.
    fn run(
        &self,
        args: &[OsString],
        heard: &mut dyn FnMut(&str),
    ) -> Result<(bool, String), NotMade> {
        let mut command = Command::new(self.program);
        command
            .args(args)
            .current_dir(self.into)
            // Has it write a file of what it does.
            .env_remove("FFREPORT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut run = Run::start(&mut command).map_err(|_| NotMade::NoProgram)?;
        let child = run.child();
        let pipes = child.stdout.take().zip(child.stderr.take());
        let (out, err) = pipes.ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        let lines = lines_of(out)?;
        let text = text_of(err)?;
        let mut last = Instant::now();
        let ended = loop {
            if self.cancel.is_cancelled() {
                return Err(NotMade::Cancelled);
            }
            match lines.recv_timeout(LOOK) {
                Ok(line) => {
                    last = Instant::now();
                    heard(&line);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => thread::sleep(LOOK),
                Err(RecvTimeoutError::Timeout) => {}
            }
            heard("");
            if let Some(ended) = run.child().try_wait()? {
                break ended;
            }
            if last.elapsed() > self.silence {
                return Err(NotMade::TooMuch);
            }
        };
        for line in lines.try_iter() {
            heard(&line);
        }
        drop(run);
        // Something it has left running may still hold the pipe.
        let text = text
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_default();
        Ok((ended.success(), text))
    }
}

/// `path` as the program takes it for a file, whatever it begins with.
fn file(path: &Path) -> OsString {
    let mut file = OsString::from("file:");
    file.push(path);
    file
}

/// What the program is asked with to read `source` of one of these `kinds`, with `before` said of it.
fn asks(source: &Path, kinds: &str, before: &[String]) -> Vec<OsString> {
    let mut args = ["-hide_banner", "-nostdin", "-protocol_whitelist", READS]
        .map(OsString::from)
        .to_vec();
    args.extend(["-format_whitelist", kinds, "-max_pixels", MOST_PIXELS].map(OsString::from));
    args.extend(before.iter().map(OsString::from));
    args.push("-i".into());
    args.push(file(source));
    args
}

/// What it is asked with to make `to` of `source` as `one` says, with no more than `room` bytes: it stops
/// there, and says that all went well.
fn converts(source: &Path, to: &Path, one: &Try, room: u64) -> Vec<OsString> {
    let mut args = [
        "-y",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
    ]
    .map(OsString::from)
    .to_vec();
    args.extend(asks(source, HOLDS, &one.before));
    args.extend(one.after.iter().map(OsString::from));
    if let Ok(room) = i64::try_from(room) {
        args.extend(["-fs".into(), room.to_string().into()]);
    }
    args.push(file(to));
    args
}

/// The lines that come over `from`, read on a thread of its own.
fn lines_of(from: impl Read + Send + 'static) -> io::Result<Receiver<String>> {
    let (tell, lines) = mpsc::channel();
    thread::Builder::new()
        .name("ffmpeg".to_owned())
        .spawn(move || {
            for line in BufReader::new(from).split(b'\n') {
                let Ok(line) = line else { return };
                if tell
                    .send(String::from_utf8_lossy(&line).into_owned())
                    .is_err()
                {
                    return;
                }
            }
        })?;
    Ok(lines)
}

/// The start and the end of the text that comes over `from`, once all of it has come.
fn text_of(mut from: impl Read + Send + 'static) -> io::Result<Receiver<String>> {
    let (tell, text) = mpsc::channel();
    thread::Builder::new()
        .name("ffmpeg".to_owned())
        .spawn(move || {
            let (mut start, mut end) = (Vec::new(), Vec::new());
            let mut some = [0; 8192];
            while let Ok(read @ 1..) = from.read(&mut some) {
                if start.len() < START {
                    start.extend_from_slice(&some[..read]);
                } else {
                    end.extend_from_slice(&some[..read]);
                    if end.len() > 2 * END {
                        end.drain(..end.len() - END);
                    }
                }
            }
            start.append(&mut end);
            // When nobody waits for it any more, nobody needs it.
            let _ = tell.send(String::from_utf8_lossy(&start).into_owned());
        })?;
    Ok(text)
}

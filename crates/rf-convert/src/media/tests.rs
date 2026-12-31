//! How songs and videos are made.

use super::holds::read_time;
use super::ways::{GIF, H264, tries};
use super::*;
use crate::{Kind, MediaFormat, What};

const SONG: &str = "\
Input #0, mp3, from 'file:/music/a.mp3':
  Metadata:
    title           : Stream #0:7: Video: h264
                    :   Stream #0:8: Audio: aac
  Duration: 00:03:25.48, start: 0.025056, bitrate: 200 kb/s
  Stream #0:0: Audio: mp3, 44100 Hz, stereo, fltp, 192 kb/s
  Stream #0:1: Video: png, rgb24(pc, gbr/unknown/unknown), 500x500 [SAR 1:1 DAR 1:1], 90k tbr, 90k tbn (attached pic)
At least one output file must be specified
";
const VIDEO: &str = "\
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'file:/v/a.mov':
  Duration: 00:01:40.00, start: 0.000000, bitrate: 8133 kb/s
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 8000 kb/s, 59.94 fps, 60 tbr, 12800 tbn (default)
      displaymatrix: rotation of -90.00 degrees
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, mono, fltp, 69 kb/s (default)
  Stream #0:2[0x3](und): Data: bin_data (text / 0x74786574)
";

fn changed(text: &str, changes: &[(&str, &str)]) -> Holds {
    let text = changes.iter().fold(text.to_owned(), |text, (from, to)| {
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    });
    read_holds(&text)
}

/// The words of each way to make `what`, one line for each.
fn words(what: &What, kind: Kind, holds: &Holds, bytes: u64) -> Vec<String> {
    let (_, tries) = tries(what, kind, holds, bytes).expect("there are ways");
    tries.iter().map(|it| it.after.join(" ")).collect()
}

fn sound(format: MediaFormat, holds: &Holds) -> Vec<String> {
    words(&What::Media(format), Kind::Sound, holds, 1000)
}

#[test]
fn what_is_in_a_file_is_read_from_what_the_program_says() {
    let song = read_holds(SONG);
    assert_eq!(song.format, "mp3");
    assert_eq!(song.length, Some(Duration::from_millis(205_480)));
    assert_eq!(song.video, None, "a picture of an album is no video");
    assert_eq!(song.cover.as_ref().map(|it| it.index), Some(1));
    let heard = song.sound.expect("a sound");
    assert_eq!((heard.index, heard.codec.as_str()), (0, "mp3"));

    let video = read_holds(VIDEO);
    assert_eq!(video.format, "mov,mp4,m4a,3gp,3g2,mj2");
    let seen = video.video.expect("a video");
    assert_eq!(seen.codec, "h264");
    assert!(seen.is("yuv420p") && !seen.is("yuv420p10le"));
    assert_eq!(seen.good_rate(), 1920 * 1080 * 6);
    assert_eq!(video.sound.expect("a sound").codec, "aac");
    assert_eq!(video.cover, None);

    assert_eq!(
        read_holds("rubbish\nStream #0:\nStream #0:1: x\n"),
        Holds::default()
    );
    assert_eq!(read_time("N/A"), None);
    assert_eq!(read_time("00:00:00.00"), None);
    assert_eq!(read_time("00:00:-1"), None);
    assert_eq!(
        read_time("4000000000:59:59.5"),
        Some(Duration::from_millis(14_400_000_003_599_500))
    );
}

#[test]
fn how_far_it_is_is_read_from_what_it_tells() {
    let told = "bitrate= 197.3kbits/s\ntotal_size=74125\nout_time_us=3005147\n\
                out_time=00:00:03.005147\nspeed=97.4x\nprogress=end\r";
    let read: Vec<_> = told.lines().filter_map(read_progress).collect();
    assert_eq!(read, [Duration::from_micros(3_005_147)]);
    assert_eq!(
        read_progress("out_time_ms=2000000"),
        Some(Duration::from_secs(2))
    );
    assert_eq!(read_progress("out_time_us=N/A"), None);
    assert_eq!(read_progress("out_time_us=-5"), None);
}

#[test]
fn its_encoders_are_read_from_its_list() {
    let list = "Encoders:\n V..... = Video\n ------\n V....D libx264              libx264 H.264\n \
                A....D aac                  AAC\n";
    let lines: Vec<_> = list.lines().map(str::to_owned).collect();
    assert_eq!(read_encoders(&lines), ["libx264", "aac"]);
}

#[test]
fn its_filters_are_read_from_its_list() {
    let list = "Filters:\n  T.. = Timeline support\n  ... = Slice\n  | = Source or sink filter\n \
                ..C scale             V->V       Scale the picture.\n \
                TS  tonemap           V->V       x\n ... amix              N->A       x\n";
    let lines: Vec<_> = list.lines().map(str::to_owned).collect();
    assert_eq!(read_filters(&lines), ["scale", "tonemap", "amix"]);
}

#[test]
fn a_wav_that_is_cut_off_is_known_by_what_it_says_at_its_start() {
    let wav = |says: u32, is: usize| {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(says.to_le_bytes());
        bytes.resize(is, 0);
        let is = is as u64;
        is_cut_off(&mut io::Cursor::new(bytes), is).expect("it is read")
    };
    assert!(!wav(9_992, 10_000));
    assert!(wav(9_992, 5_000));
    // Some count one byte or a few too many, and some do not know yet how long it gets.
    assert!(!wav(10_000, 10_000));
    assert!(!wav(u32::MAX, 10_000) && !wav(0, 10_000));
    let mut other = io::Cursor::new(b"RF64\0\x01\0\0WAVE");
    assert!(!is_cut_off(&mut other, 12).expect("it is read"));
}

#[test]
fn how_much_a_sound_is_is_reckoned_from_what_is_said_of_it() {
    for (says, samples) in [
        ("48000 Hz, 5.1(side), fltp, 640 kb/s", Some(288_000)),
        ("44100 Hz, stereo, s16", Some(88_200)),
        ("8000 Hz, 3 channels, s16", Some(24_000)),
        ("44100 Hz, s16", None),
        ("mono, s16", None),
    ] {
        let line = format!("  Stream #0:0: Audio: ac3, {says}");
        let sound = read_holds(&line).sound.expect("a sound");
        assert_eq!(sound.samples(), samples, "{says}");
    }
}

#[test]
fn why_it_failed_is_read_from_what_it_complains_of() {
    assert_eq!(why("[vost#0:0] Unknown encoder 'x'\n"), NotMade::NoCodec);
    assert_eq!(
        why("Error while opening encoder - maybe\n"),
        NotMade::NoCodec
    );
    assert_eq!(
        why("Invalid data found when processing input"),
        NotMade::Broken
    );
    assert_eq!(why(""), NotMade::Broken);
    assert!(matches!(
        why("av_write: No space left on device"),
        NotMade::Io { .. }
    ));
}

#[test]
fn a_source_is_never_taken_for_an_option_or_an_address() {
    let source = Path::new("-i http://x.mp4");
    let args = converts(source, Path::new("/to/-y.mp3"), &Try::default(), u64::MAX);
    let at = args.iter().position(|it| it == "-i").expect("a source");
    assert_eq!(args[at + 1], "file:-i http://x.mp4");
    assert_eq!(args.last().expect("one"), "file:/to/-y.mp3");
    let said = |name: &str, value: &str| {
        let at = args.iter().position(|it| it == name).expect(name);
        assert_eq!(args[at + 1], value);
    };
    said("-protocol_whitelist", "file,pipe");
    said("-progress", "pipe:1");
    said("-format_whitelist", HOLDS);
    assert!(args[..at].iter().any(|it| it == "-nostdin"));
    // Those that read other files.
    for list in ["concat", "hls", "dash", "image2", "lavfi", "sdp", "imf"] {
        assert!(!HOLDS.split(',').any(|it| it == list), "{list}");
    }
    assert!(!HOLDS.contains(' '));
}

#[test]
fn songs_keep_their_tags_and_their_picture() {
    let song = read_holds(SONG);
    let mp3 = sound(MediaFormat::Mp3, &song);
    assert_eq!(
        mp3[0],
        "-map 0:0 -map 0:1 -c:v copy -disposition:v:0 attached_pic -c:a copy \
         -id3v2_version 3 -f mp3",
    );
    assert_eq!(mp3[1], "-map 0:0 -c:a copy -id3v2_version 3 -f mp3");
    assert!(mp3[2].contains("-c:a libmp3lame -b:a 192k"), "{}", mp3[2]);
    let m4a = sound(MediaFormat::M4a, &song);
    assert!(m4a[0].contains("0:1") && m4a[0].contains("-c:a aac -b:a 192k"));
    assert!(m4a[0].ends_with("-movflags +faststart -f ipod"));
    let flac = sound(MediaFormat::Flac, &song);
    assert!(flac[0].contains("0:1") && flac[0].ends_with("-c:a flac -sample_fmt s16 -f flac"));
    assert_eq!(
        sound(MediaFormat::Wav, &song),
        ["-map 0:0 -c:a pcm_s16le -rf64 auto -f wav"]
    );

    // The tags of an Ogg file are those of its sound.
    let ogg = changed(SONG, &[("#0, mp3", "#0, ogg"), (": mp3", ": vorbis")]);
    assert!(sound(MediaFormat::Mp3, &ogg)[0].starts_with("-map 0:0 -map_metadata 0:s:0 "));
    // More than 16 bits stay.
    let deep = changed(SONG, &[(": mp3,", ": flac,"), ("fltp", "s32 (24 bit)")]);
    assert!(sound(MediaFormat::Wav, &deep)[0].contains("pcm_s24le"));
    assert!(!sound(MediaFormat::Flac, &deep)[0].contains("s16"));
    // A picture that would have to be made anew is left out.
    let other = changed(SONG, &[("Video: png", "Video: bmp")]);
    assert_eq!(other.cover, None);
}

#[test]
fn what_plays_everywhere_already_is_copied_into_an_mp4() {
    let to = What::Media(MediaFormat::Mp4);
    let mp4 = |holds: &Holds| words(&to, Kind::Video, holds, 1000);
    let same = mp4(&read_holds(VIDEO));
    assert_eq!(
        same[0],
        "-map 0:0 -c:v copy -map 0:1 -c:a copy -movflags +faststart -f mp4"
    );
    // When that is refused.
    assert!(same[1].starts_with("-map 0:0 -c:v h264_videotoolbox -b:v 12441600 "));

    let sound = mp4(&changed(VIDEO, &[("Audio: aac", "Audio: opus")]));
    assert!(sound[0].contains("-c:v copy") && sound[0].contains("-c:a aac -b:a 192k"));
    for (from, to) in [("Video: h264", "Video: hevc"), ("yuv420p(", "yuv420p10le(")] {
        let made = mp4(&changed(VIDEO, &[(from, to)]));
        assert!(made.iter().all(|it| !it.contains("-c:v copy")), "{to}");
        assert!(
            made.iter()
                .all(|it| it.contains("-pix_fmt yuv420p -vf scale=")),
            "{to}"
        );
        let first: Vec<_> = H264
            .iter()
            .map(|it| made.iter().position(|m| m.contains(it)))
            .collect();
        assert!(first.is_sorted() && first[0] == Some(0), "{first:?}");
    }
    let silent = VIDEO
        .lines()
        .filter(|it| !it.contains("Audio"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        mp4(&read_holds(&silent))[0],
        "-map 0:0 -c:v copy -movflags +faststart -f mp4"
    );
}

#[test]
fn what_a_file_has_not_is_not_made_of_it() {
    let song = read_holds(SONG);
    for format in [MediaFormat::Mp4, MediaFormat::Gif] {
        let made = tries(&What::Media(format), Kind::Sound, &song, 1000);
        assert_eq!(made, Err(NotMade::Nothing));
    }
    let silent = read_holds("  Stream #0:0: Video: h264, yuv420p, 64x64\n");
    let made = tries(&What::Media(MediaFormat::Mp3), Kind::Video, &silent, 1000);
    assert_eq!(made, Err(NotMade::Nothing));
    assert_eq!(
        tries(&What::Pdf, Kind::Sound, &song, 1000),
        Err(NotMade::Nothing)
    );
}

#[test]
fn a_gif_shows_the_first_seconds_only() {
    let (end, tries) = tries(
        &What::Media(MediaFormat::Gif),
        Kind::Video,
        &read_holds(VIDEO),
        1000,
    )
    .expect("a way");
    assert_eq!((end, tries.len()), (".gif", 1));
    assert_eq!(tries[0].before, ["-t", "15"]);
    assert_eq!(tries[0].length, Some(GIF));
    assert!(
        tries[0]
            .after
            .iter()
            .any(|it| it.starts_with("fps=12,scale='min(480,iw)'"))
    );
}

#[test]
fn a_smaller_file_is_given_the_bits_that_there_is_room_for() {
    let smaller = |at_most| What::Smaller { at_most };
    // 100 seconds: ten million bytes are 800 000 bits a second.
    let video = read_holds(VIDEO);
    let (end, ways) =
        tries(&smaller(Some(10_000_000)), Kind::Video, &video, 100_000_000).expect("ways");
    assert_eq!(end, ".mp4");
    assert!(ways.iter().all(|it| it.most == Some(10_000_000)));
    let with: Vec<_> = ways
        .iter()
        .filter(|it| it.encoders == ["libx264", "aac"])
        .collect();
    assert_eq!(with.len(), 2);
    let said = with[0].after.join(" ");
    assert!(
        said.contains("-b:v 649800 -maxrate 649800 -bufsize 649800"),
        "{said}"
    );
    assert!(
        said.contains("min(854,iw)") && said.contains("-c:a aac -b:a 95000"),
        "{said}"
    );
    assert!(with[1].after.join(" ").contains("min(480,iw)"));

    // Without a limit it is a fifth smaller, or not at all.
    let (_, ways) = tries(&smaller(None), Kind::Video, &video, 10_000_000).expect("ways");
    assert_eq!(ways[0].most, Some(9_999_999));

    let song = read_holds(SONG);
    let rates = |at_most, bytes| {
        let made = tries(&smaller(at_most), Kind::Sound, &song, bytes)?;
        let first: Vec<_> = made
            .1
            .iter()
            .filter(|it| it.encoders == ["libmp3lame"])
            .collect();
        let rate = |it: &&Try| {
            it.after[it.after.iter().position(|it| it == "-b:a").expect("a rate") + 1].clone()
        };
        Ok((made.0, first.iter().map(rate).collect::<Vec<_>>()))
    };
    // 205 seconds: 3 000 000 bytes are 116 000 bits a second, and a little is kept free.
    let picked = ["96k", "96k", "80k", "80k"].map(str::to_owned).to_vec();
    assert_eq!(rates(Some(3_000_000), 5_000_000), Ok((".mp3", picked)));
    assert_eq!(rates(Some(300_000), 5_000_000), Err(NotMade::NotSmaller));
    // It is so small already.
    assert_eq!(rates(Some(5_000_000), 5_000_000), Err(NotMade::NotSmaller));
    let no_length = Holds {
        length: None,
        ..video
    };
    let made = tries(&smaller(Some(1000)), Kind::Video, &no_length, 5000);
    assert_eq!(made, Err(NotMade::NotSmaller));
}

/// `VIDEO` as a phone or a camera of today makes it, with more light than a screen has.
fn bright(codec: &str, light: &str) -> Holds {
    let colors = format!("yuv420p10le(tv, bt2020nc/bt2020/{light},");
    let changes = [("Video: h264", codec), ("yuv420p(tv, bt709,", &colors)];
    changed(VIDEO, &changes)
}

#[test]
fn a_video_with_more_light_than_a_screen_has_is_made_for_one() {
    for light in ["arib-std-b67", "smpte2084"] {
        let holds = bright("Video: hevc", light);
        let smaller = What::Smaller {
            at_most: Some(10_000_000),
        };
        for what in [What::Media(MediaFormat::Mp4), smaller] {
            let made = words(&what, Kind::Video, &holds, 100_000_000);
            for made in made.iter().filter(|it| !it.contains("-c:v copy")) {
                let is_made = made.contains("tonemap=") && made.contains("zscale=");
                assert!(is_made, "{made}");
                let told = ["-color_primaries", "-color_trc", "-colorspace"];
                let is_told = told.iter().all(|it| made.contains(&format!("{it} bt709")));
                assert!(is_told, "{made}");
            }
            // Without the filters for that its pictures stay as they are, where they can.
            let kept: Vec<_> = made.iter().filter(|it| it.contains("-c:v copy")).collect();
            if what == What::Media(MediaFormat::Mp4) {
                assert_eq!(made.last(), kept.last().copied());
                assert!(kept[0].contains("-tag:v hvc1"), "{kept:?}");
            } else {
                assert_eq!(kept, [&""; 0]);
            }
        }
        let gif = words(&What::Media(MediaFormat::Gif), Kind::Video, &holds, 1000);
        assert!(gif[0].contains("tonemap="), "{gif:?}");
        // One of another kind plays nowhere else as it is.
        let made = words(
            &What::Media(MediaFormat::Mp4),
            Kind::Video,
            &bright("Video: vp9", light),
            1000,
        );
        assert!(made.iter().all(|it| !it.contains("-c:v copy")));
    }
    // An older one is made as it was.
    let to = What::Media(MediaFormat::Mp4);
    let made = words(&to, Kind::Video, &read_holds(VIDEO), 1000);
    assert!(made.iter().all(|it| !it.contains("tonemap")));
    assert!(made.iter().all(|it| !it.contains("-color_trc")));
}

#[test]
fn a_video_keeps_all_its_sounds_and_its_words() {
    const MORE: &str = "\
  Stream #0:2(kor): Audio: ac3, 48000 Hz, 5.1(side), fltp, 640 kb/s
  Stream #0:3(kor): Subtitle: subrip (srt) (default)
  Stream #0:4(eng): Subtitle: ass (ssa)
";
    const PICTURES: &str = "  Stream #0:5(eng): Subtitle: hdmv_pgs_subtitle, 1920x1080\n";
    let (first, _) = VIDEO.split_once("  Stream #0:2").expect("a stream");
    let to = What::Media(MediaFormat::Mp4);
    let ways = |more: &str, what: &What| {
        let holds = read_holds(&format!("{first}{more}"));
        let (_, mut ways) = tries(what, Kind::Video, &holds, 100_000_000).expect("ways");
        // Those of a program with one encoder of AAC.
        ways.retain(|it| it.encoders.iter().all(|it| !it.starts_with("aac_")));
        ways
    };
    let said = |one: &Try| one.after.join(" ");
    let made = ways(MORE, &to);
    assert_eq!(
        said(&made[0]),
        "-map 0:0 -c:v copy -map 0:1 -map 0:2 -c:a aac -b:a 192k -map 0:3 -map 0:4 \
         -c:s mov_text -movflags +faststart -f mp4"
    );
    assert!(!made[0].is_partial);
    // When it cannot write the words, they are left out, and that is told.
    assert_eq!(
        said(&made[1]),
        "-map 0:0 -c:v copy -map 0:1 -map 0:2 -c:a aac -b:a 192k -movflags +faststart -f mp4"
    );
    assert!(made[1].is_partial);
    // Then all sounds but the first: this program may not know one.
    assert_eq!(
        said(&made[2]),
        "-map 0:0 -c:v copy -map 0:1 -c:a copy -movflags +faststart -f mp4"
    );
    assert!(made[2].is_partial);
    let both = MORE.replace("ac3", "aac");
    assert!(said(&ways(&both, &to)[0]).contains("-map 0:1 -map 0:2 -c:a copy"));

    // Words that are pictures have no place there.
    let made = ways(&format!("{MORE}{PICTURES}"), &to);
    assert!(!said(&made[0]).contains("0:5") && made[0].is_partial);

    // Where there is little room the first sound goes before the others.
    let smaller = |most| What::Smaller {
        at_most: Some(most),
    };
    let made = ways(MORE, &smaller(20_000_000));
    assert!(said(&made[0]).contains("-map 0:1 -map 0:2 -c:a aac"));
    assert!(!made[0].is_partial);
    let made = ways(MORE, &smaller(2_000_000));
    assert!(!said(&made[0]).contains("0:2") && made[0].is_partial);

    // The program says `none` of one that it does not know, which may be the first.
    let unknown = "  Stream #0:2: Audio: none (apac / 0x63617061), 48000 Hz, 4 channels, 1 kb/s\n";
    let known = "  Stream #0:3: Audio: aac (LC), 44100 Hz, stereo, fltp\n";
    let holds = read_holds(&format!("{unknown}{known}"));
    assert_eq!(holds.sound.map(|it| it.index), Some(3));
    assert_eq!(holds.more_sounds.len(), 1);
    assert_eq!(read_holds(unknown).sound.map(|it| it.index), Some(2));

    // A song is one of them.
    let song = |more: &str| ways(more, &What::Media(MediaFormat::Mp3));
    assert!(song(MORE)[0].is_partial);
    assert!(!song("")[0].is_partial);
}

#[cfg(unix)]
mod runs {
    use std::io::Write as _;

    use tempfile::TempDir;

    use super::*;

    /// A program that says it has `encoders` and the filters `zscale` and `tonemap`, says `VIDEO` of
    /// every file, and does what `body` says when it is to convert: `$to` is where to.
    struct Fake {
        folder: TempDir,
        /// How many bytes it may write.
        room: u64,
    }

    impl Fake {
        fn new(encoders: &str, body: &str) -> Fake {
            let folder = tempfile::tempdir().expect("a folder");
            fs::write(folder.path().join("says"), VIDEO).expect("written");
            fs::write(folder.path().join("made"), VIDEO).expect("written");
            fs::write(folder.path().join("filters"), "zscale tonemap").expect("written");
            fs::write(folder.path().join("a.mov"), [7; 4000]).expect("written");
            fs::create_dir(folder.path().join("into")).expect("a folder");
            let script = format!(
                "#!/bin/sh\nhere=$(dirname \"$0\")\nprintf '%s ' \"$@\" >> \"$here/asked\"\n\
                 echo >> \"$here/asked\"\nfor to; do :; done\nto=${{to#file:}}\n\
                 case \" $* \" in\n*' -encoders '*) for it in {encoders}; do echo \" V....D $it x\"; \
                 done; exit 0;;\n*' -filters '*) for it in $(cat \"$here/filters\"); do \
                 echo \" ..C $it V->V x\"; done; exit 0;;\n*' -progress '*) ;;\n\
                 *'/into/'*) cat \"$here/made\" >&2; exit 1;;\n\
                 *) cat \"$here/says\" >&2; exit 1;;\nesac\n{body}\n",
            );
            // Written by another program: one that this has open to write cannot be started, and
            // the programs that other tests start would have it open for a moment.
            let mut writes = Command::new("/bin/sh")
                .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
                .arg(folder.path().join("ffmpeg"))
                .stdin(Stdio::piped())
                .spawn()
                .expect("a shell");
            let mut to = writes.stdin.take().expect("piped");
            to.write_all(script.as_bytes()).expect("written");
            drop(to);
            assert!(writes.wait().expect("ended").success());
            Fake {
                folder,
                room: u64::MAX,
            }
        }

        fn make(
            &self,
            what: &What,
            cancel: &CancelToken,
        ) -> (Result<Vec<Made>, NotMade>, Vec<f32>) {
            let mut told = Vec::new();
            let into = self.folder.path().join("into");
            let made = make_with(
                &self.folder.path().join("ffmpeg"),
                self.room,
                &mut Work {
                    what,
                    kind: Kind::Video,
                    sources: &[self.folder.path().join("a.mov")],
                    passwords: &[],
                    into: &into,
                    tell: &mut |done| told.push(done),
                    cancel,
                },
            );
            if made.is_err() {
                let left = fs::read_dir(&into).expect("a folder").count();
                assert_eq!(left, 0, "something is left behind");
            }
            (made, told)
        }

        /// Has it say of its source, or of what it made, what `VIDEO` says with these `changes`.
        fn says(&self, of: &str, changes: &[(&str, &str)]) {
            let text = changes
                .iter()
                .fold(VIDEO.to_owned(), |text, (from, to)| text.replace(from, to));
            fs::write(self.folder.path().join(of), text).expect("written");
        }

        /// What it was asked to convert, one line each.
        fn asked(&self) -> Vec<String> {
            let asked = fs::read_to_string(self.folder.path().join("asked")).expect("read");
            asked
                .lines()
                .filter(|it| it.contains("-progress"))
                .map(str::to_owned)
                .collect()
        }
    }

    const MP4: What = What::Media(MediaFormat::Mp4);

    #[test]
    fn a_file_is_made_and_told_of_as_it_grows() {
        let fake = Fake::new(
            "aac",
            "echo out_time_us=25000000; echo out_time_us=N/A; echo out_time_us=50000000; \
             echo made > \"$to\"",
        );
        let (made, mut told) = fake.make(&MP4, &CancelToken::new());
        let made = made.expect("made");
        assert_eq!(made.len(), 1);
        told.dedup();
        assert_eq!(made[0].name, "a.mp4");
        assert_eq!(fs::read(&made[0].path).expect("read"), b"made\n");
        assert_eq!(told, [0.25, 0.5, 1.0]);
    }

    #[test]
    fn who_waits_hears_of_one_that_says_nothing() {
        let fake = Fake::new(
            "aac",
            "echo out_time_us=25000000; sleep 1; echo made > \"$to\"",
        );
        let (made, told) = fake.make(&MP4, &CancelToken::new());
        assert!(made.is_ok());
        let same = told.iter().filter(|it| (**it - 0.25).abs() < 0.001).count();
        assert!(same > 4, "{told:?}");
    }

    #[test]
    fn the_next_encoder_is_tried_when_one_fails() {
        let fake = Fake::new(
            "aac libx264 h264_mf mpeg4",
            "echo half > \"$to\"\ncase \" $* \" in *' libx264 '*) echo made > \"$to\";; \
             *) echo 'Error while opening encoder' >&2; exit 1;; esac",
        );
        let (made, _) = fake.make(&MP4, &CancelToken::new());
        assert_eq!(
            fs::read(&made.expect("made")[0].path).expect("read"),
            b"made\n"
        );
        let asked = fake.asked();
        assert_eq!(asked.len(), 3, "{asked:?}");
        assert!(asked[0].contains("-c:v copy") && asked[1].contains("h264_mf"));
    }

    #[test]
    fn a_program_without_an_encoder_makes_nothing() {
        let fails = "echo half > \"$to\"; echo 'Could not write header' >&2; exit 1";
        let (made, _) = Fake::new("aac", fails).make(&MP4, &CancelToken::new());
        assert_eq!(made, Err(NotMade::Broken));
        let fake = Fake::new("aac", fails);
        let (made, _) = fake.make(&What::Media(MediaFormat::Gif), &CancelToken::new());
        assert_eq!(made, Err(NotMade::NoCodec));
        assert_eq!(fake.asked(), Vec::<String>::new());
        // One that says all is well and wrote nothing.
        let (made, _) = Fake::new("gif", ": > \"$to\"")
            .make(&What::Media(MediaFormat::Gif), &CancelToken::new());
        assert_eq!(made, Err(NotMade::Broken));
    }

    #[test]
    fn what_is_shorter_than_its_source_is_not_passed_for_it() {
        const WHOLE: &str = "00:01:40.00";
        const MP3: What = What::Media(MediaFormat::Mp3);
        const GUESSED: &str =
            "[mp3 @ 0x5] Estimating duration from bitrate, this may be inaccurate\n  ";
        let broken = Err(NotMade::Broken);
        for (what, length, complaint, came) in [
            (MP4, WHOLE, "", Ok(false)),
            // The last picture or sound may end a little sooner.
            (MP4, "00:01:39.10", "", Ok(false)),
            // Cut in half.
            (MP4, "00:00:49.20", "stream 1: partial file", broken.clone()),
            (MP4, "00:00:49.20", "", broken.clone()),
            // Damaged in its midst, where something is shown instead.
            (MP4, WHOLE, "Invalid NAL unit size", Ok(true)),
            // The sound of a video may be shorter than that, or be cut off: nobody knows.
            (MP3, "00:00:49.20", "", Ok(true)),
            (MP3, "00:00:49.20", "Header missing", broken.clone()),
            (What::Media(MediaFormat::Gif), "00:00:15.00", "", Ok(false)),
            (
                What::Media(MediaFormat::Gif),
                "00:00:05.00",
                "partial file",
                broken,
            ),
        ] {
            let body = format!("echo '{complaint}' >&2; echo made > \"$to\"");
            let quiet = "echo made > \"$to\"";
            let body = if complaint.is_empty() { quiet } else { &body };
            let fake = Fake::new("aac libmp3lame gif mpeg4", body);
            fake.says("made", &[(WHOLE, length)]);
            let (made, _) = fake.make(&what, &CancelToken::new());
            let made = made.map(|made| made[0].is_partial);
            assert_eq!(made, came, "{what:?}, {length}, {complaint}");
            // Another encoder makes no more of it.
            assert_eq!(fake.asked().len(), 1, "{what:?}, {length}");
        }
        // How long the source is may be a guess of the program.
        let fake = Fake::new("aac", "echo made > \"$to\"");
        fake.says("says", &[("Duration", &format!("{GUESSED}Duration"))]);
        fake.says("made", &[(WHOLE, "00:00:49.20")]);
        let (made, _) = fake.make(&MP4, &CancelToken::new());
        assert!(!made.expect("made")[0].is_partial);
    }

    #[test]
    fn a_bright_video_is_not_made_dull_by_a_program_that_cannot_do_better() {
        let bright = [
            ("Video: h264", "Video: hevc"),
            (
                "yuv420p(tv, bt709,",
                "yuv420p10le(tv, bt2020nc/bt2020/smpte2084,",
            ),
        ];
        let gif = What::Media(MediaFormat::Gif);
        for filters in ["zscale tonemap", "zscale", ""] {
            let fake = Fake::new("aac libx264 gif", "echo made > \"$to\"");
            fake.says("says", &bright);
            let place = fake.folder.path().join("filters");
            fs::write(place, filters).expect("written");
            let can = filters.contains("tonemap");
            let (made, _) = fake.make(&gif, &CancelToken::new());
            assert_eq!(made.is_ok(), can);
            assert!(can || made == Err(NotMade::NoCodec));
            let (made, _) = fake.make(&MP4, &CancelToken::new());
            assert!(made.is_ok());
            let last = fake.asked().pop().expect("asked");
            assert_eq!(last.contains("libx264"), can, "{last}");
            assert_eq!(last.contains("-c:v copy"), !can, "{last}");
        }
    }

    #[test]
    fn a_disk_is_not_filled_up() {
        const WAV: What = What::Media(MediaFormat::Wav);
        // 100 seconds of 44 100 numbers of two bytes.
        for (room, came) in [
            (u64::MAX, None),
            (9_000_000, None),
            (8_820_000, Some(NotMade::TooLarge)),
        ] {
            let mut fake = Fake::new("pcm_s16le", "echo made > \"$to\"");
            fake.room = room;
            let (made, _) = fake.make(&WAV, &CancelToken::new());
            assert_eq!(made.err(), came, "{room}");
            // How long a WAV file gets is known before.
            let asked = fake.asked();
            assert_eq!(asked.len(), usize::from(room > 8_820_000));
            let is_limited = asked.iter().any(|it| it.contains(" -fs 9000000 file:"));
            assert_eq!(is_limited, room == 9_000_000, "{asked:?}");
        }
        // Of others it is not: the program stops where it is told to, and says that all is well.
        for (room, came) in [(1001, None), (1000, Some(NotMade::TooLarge))] {
            let mut fake = Fake::new("aac", "head -c 1000 /dev/zero > \"$to\"");
            fake.room = room;
            let (made, _) = fake.make(&MP4, &CancelToken::new());
            assert_eq!(made.err(), came, "{room}");
            assert_eq!(fake.asked().len(), 1);
        }
    }

    #[test]
    fn a_full_disk_ends_it_at_once() {
        let fake = Fake::new(
            "aac libx264",
            "echo 'x: No space left on device' >&2; exit 1",
        );
        let (made, _) = fake.make(&MP4, &CancelToken::new());
        assert!(matches!(made, Err(NotMade::Io { .. })));
        assert_eq!(fake.asked().len(), 1);
    }

    #[test]
    fn one_that_stays_too_large_is_tried_twice() {
        let fake = Fake::new("aac libx264 mpeg4", "head -c 5000 /dev/zero > \"$to\"");
        fs::write(fake.folder.path().join("a.mov"), vec![7; 3_000_000]).expect("written");
        let smaller = What::Smaller {
            at_most: Some(2_000_000),
        };
        let (made, _) = fake.make(&smaller, &CancelToken::new());
        assert!(made.is_ok());

        let fake = Fake::new("aac libx264 mpeg4", "head -c 2000001 /dev/zero > \"$to\"");
        fs::write(fake.folder.path().join("a.mov"), vec![7; 3_000_000]).expect("written");
        let (made, _) = fake.make(&smaller, &CancelToken::new());
        assert_eq!(made, Err(NotMade::NotSmaller));
        assert_eq!(fake.asked().len(), 2);

        // A Mac has two encoders of AAC: the second with as many bits is not worth a try.
        let fake = Fake::new(
            "aac aac_at h264_videotoolbox",
            "case \" $* \" in *'min(480,iw)'*) size=5000;; *) size=2000001;; esac\n\
             head -c $size /dev/zero > \"$to\"",
        );
        fs::write(fake.folder.path().join("a.mov"), vec![7; 3_000_000]).expect("written");
        let (made, _) = fake.make(&smaller, &CancelToken::new());
        assert!(made.is_ok(), "{made:?}");
        assert_eq!(fake.asked().len(), 2);
    }

    #[test]
    fn a_cancelled_one_ends_at_once_and_leaves_nothing() {
        let fake = Fake::new("aac", "echo half > \"$to\"; echo out_time_us=1; sleep 60");
        let cancel = CancelToken::new();
        let begun = Instant::now();
        let into = fake.folder.path().join("into/a.mp4");
        let made = thread::scope(|scope| {
            scope.spawn(|| {
                while !into.exists() && begun.elapsed() < Duration::from_secs(20) {
                    thread::sleep(Duration::from_millis(5));
                }
                cancel.cancel();
            });
            fake.make(&MP4, &cancel).0
        });
        assert_eq!(made, Err(NotMade::Cancelled));
        assert!(begun.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn one_that_says_nothing_for_too_long_is_ended() {
        let fake = Fake::new("aac", "sleep 60");
        let cancel = CancelToken::new();
        let tool = Tool {
            program: &fake.folder.path().join("ffmpeg"),
            into: fake.folder.path(),
            room: u64::MAX,
            cancel: &cancel,
            silence: Duration::from_millis(200),
        };
        let job = Job {
            source: &fake.folder.path().join("a.mov"),
            to: Path::new("/none"),
            is_guess: false,
        };
        let made = tool.convert(&job, &Try::default(), &mut |_| {});
        assert_eq!(made, Err(NotMade::TooMuch));
    }
}

#[test]
fn what_cannot_be_started_is_no_program() {
    let folder = tempfile::tempdir().expect("a folder");
    let source = folder.path().join("a.mp3");
    fs::write(&source, b"ID3").expect("written");
    let mut work = Work {
        what: &What::Media(MediaFormat::Wav),
        kind: Kind::Sound,
        sources: &[source],
        passwords: &[],
        into: folder.path(),
        tell: &mut |_| {},
        cancel: &CancelToken::new(),
    };
    let made = make_with(&folder.path().join("none"), u64::MAX, &mut work);
    assert_eq!(made, Err(NotMade::NoProgram));
}

//! The light's pictures and its rest, at times the tests give; and what lies on the glass stays
//! readable in every theme, whatever the light does.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::light::hue::{Hue, Tally};
use crate::light::paint::paint;
use crate::stickers::Label;
use crate::theme::{Builtin, contrast, label_color, stain_strength, stain_veil};

const LEFT: Area = Area {
    x: 246.0,
    y: 68.0,
    width: 476.0,
    height: 736.0,
};
const RIGHT: Area = Area {
    x: 736.0,
    y: 68.0,
    width: 340.0,
    height: 736.0,
};

fn sky(path: &str, held: &[(Hue, usize)]) -> Sky {
    let hues = held
        .iter()
        .flat_map(|(hue, count)| std::iter::repeat_n(*hue, *count));
    Sky::of(Path::new(path), hues.collect::<Tally>())
}

/// A window of two panes, each with a folder, under `theme`; nothing moves in it yet.
fn stage(theme: Builtin, motion: Motion, now: Instant) -> Stage<u32> {
    let mut stage = Stage::default();
    stage.dress(&theme.tokens(), motion);
    stage.lay_out(1300.0, 820.0, [Some(LEFT), Some(RIGHT)]);
    stage.show(
        0,
        Some(sky("/home/a", &[(Hue::Picture, 90), (Hue::Video, 9)])),
        now,
    );
    stage.show(
        1,
        Some(sky("/home/b", &[(Hue::Code, 40), (Hue::Folder, 8)])),
        now,
    );
    let settled = now + FADE;
    while let Some((_, Some(_))) = stage.next(settled) {}
    stage
}

fn ms(count: u64) -> Duration {
    Duration::from_millis(count)
}

/// The pictures from `now` on for `long`, each asked for when the one before said.
fn play(stage: &mut Stage<u32>, mut now: Instant, long: Duration) -> Vec<Scene> {
    let end = now + long;
    let mut scenes = Vec::new();
    while let Some((scene, next)) = stage.next(now) {
        scenes.push(scene);
        match next {
            Some(next) if now + next <= end => now += next,
            _ => break,
        }
    }
    scenes
}

#[test]
fn a_theme_without_light_has_no_picture() {
    let now = Instant::now();
    for theme in [Builtin::Light, Builtin::Dark, Builtin::HighContrast] {
        let mut stage = stage(theme, Motion::Flowing, now);
        assert!(!stage.lit());
        stage.used(now);
        stage.work(1, Some(0), Some(1), now);
        stage.work_ended(1, End::Done, now);
        assert_eq!(stage.next(now), None, "{theme:?}");
    }
}

/// While nothing changes and nobody uses the window, no next picture is ever due.
#[test]
fn the_light_rests_when_nothing_happens() {
    let now = Instant::now();
    for motion in Motion::ALL {
        let mut stage = stage(Builtin::Firefly, motion, now);
        let later = now + Duration::from_secs(60);
        assert_eq!(stage.next(later), None, "{motion:?}");
        // One picture for what is new, and rest again.
        stage.lay_out(1200.0, 800.0, [Some(LEFT), Some(RIGHT)]);
        let (scene, next) = stage.next(later).expect("a new size");
        assert_eq!((scene.width, next), (1200.0, None), "{motion:?}");
        assert_eq!(stage.next(later), None, "{motion:?}");
    }
}

/// 흐르게 sways while the window is used and for a while after; it stops with the window behind
/// another one, and 잔잔하게 never does it.
#[test]
fn the_light_sways_only_while_the_window_is_used() {
    let now = Instant::now() + Duration::from_secs(9);
    let mut flowing = stage(Builtin::Firefly, Motion::Flowing, now);
    let now = now + Duration::from_secs(60);
    flowing.used(now);
    let scenes = play(&mut flowing, now, Duration::from_secs(60));
    let seconds = AWAKE.as_millis() / SWAY.as_millis();
    let count = scenes.len() as u128;
    assert!((seconds..=seconds + 3).contains(&count), "{count}");
    assert!(scenes[9].time > scenes[2].time);
    assert_eq!(flowing.next(now + Duration::from_secs(61)), None);

    // It goes on from where it stood: a rest of an hour does not make it jump.
    let stood = scenes.last().expect("one").time;
    let hour = now + Duration::from_secs(3600);
    flowing.used(hour);
    let (scene, _) = flowing.next(hour).expect("it sways again");
    assert!((scene.time - stood).abs() < 0.2, "{} {stood}", scene.time);
    flowing.in_front(false, hour);
    assert!(play(&mut flowing, hour, ms(500)).len() < 2);

    let mut calm = stage(Builtin::Firefly, Motion::Calm, now);
    let now = now + Duration::from_secs(60);
    calm.used(now);
    assert_eq!(calm.next(now), None);
}

/// A folder's lights go softly to those of the next one, also when that changes on the way.
#[test]
fn the_lights_move_to_the_next_folder() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Dawn, Motion::Calm, start);
    let now = start + Duration::from_secs(5);
    let before = stage.lights(0, now);
    let next = sky("/home/c", &[(Hue::Archive, 12)]);
    stage.show(0, Some(next), now);
    assert_eq!(stage.lights(0, now), before);
    let half = stage.lights(0, now + FADE / 2);
    assert_ne!(half, before);
    // Another one on the way: from where they are.
    let other = sky("/home/d", &[]);
    stage.show(0, Some(other), now + FADE / 2);
    assert_eq!(stage.lights(0, now + FADE / 2), half);
    let scenes = play(&mut stage, now + FADE / 2, Duration::from_secs(5));
    assert!((15..40).contains(&scenes.len()), "{}", scenes.len());
    let tokens = Builtin::Dawn.tokens().light.expect("light");
    let last = &scenes.last().expect("one").panes[0];
    assert_eq!(last.lights, other.lights(&tokens));

    // 멈춤: at once, in one picture.
    stage.dress(&Builtin::Dawn.tokens(), Motion::Still);
    stage.show(0, Some(next), now + Duration::from_secs(9));
    let scenes = play(
        &mut stage,
        now + Duration::from_secs(9),
        Duration::from_secs(5),
    );
    assert_eq!(scenes.len(), 1);
    assert_eq!(scenes[0].panes[0].lights, next.lights(&tokens));
}

#[test]
fn a_copy_streams_to_its_pane_and_rises_there() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Firefly, Motion::Calm, start);
    let now = start + Duration::from_secs(5);
    stage.work(7, Some(0), Some(1), now);
    // A quick job does not show.
    let (scene, next) = stage.next(now).expect("it began");
    assert_eq!(scene.flow.expect("a flow").strength, 0.0);
    assert_eq!(next, Some(STREAM));
    stage.progress(7, 0.5);
    let scenes = play(&mut stage, now, Duration::from_secs(3));
    let flow = scenes.last().and_then(|scene| scene.flow).expect("a flow");
    assert_eq!((flow.from, flow.to), (Some(LEFT), RIGHT));
    assert_eq!(flow.strength, 1.0);
    assert!((flow.done.expect("told") - 0.5).abs() < 0.02, "{flow:?}");

    let ended = now + Duration::from_secs(3);
    stage.work_ended(7, End::Done, ended);
    let scenes = play(&mut stage, ended, Duration::from_secs(9));
    let ring = scenes[3].ripples.first().expect("a ring");
    assert_eq!(ring.at, RIGHT.middle());
    assert!(scenes[9].ripples[0].age > ring.age);
    let last = scenes.last().expect("one");
    assert_eq!((last.flow, last.ripples.len()), (None, 0));
    assert_eq!(stage.next(ended + Duration::from_secs(9)), None);
}

/// A job that ends, or waits, while a theme without light shows is forgotten; and a stream takes its
/// time while another window is in front, but for its end.
#[test]
fn a_stream_does_not_outlive_its_job_nor_hurry_unseen() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Aurora, Motion::Calm, start);
    let now = start + Duration::from_secs(5);
    stage.work(1, Some(0), Some(1), now);
    let pace = |stage: &mut Stage<u32>, now| stage.next(now).and_then(|(_, next)| next);
    assert_eq!(pace(&mut stage, now + ms(20)), Some(STREAM));
    stage.in_front(false, now + ms(30));
    assert_eq!(pace(&mut stage, now + ms(40)), Some(BEHIND));
    stage.in_front(true, now + ms(50));
    assert_eq!(pace(&mut stage, now + ms(60)), Some(STREAM));

    stage.dress(&Builtin::Dark.tokens(), Motion::Calm);
    assert!(stage.works.is_empty());
    let later = now + Duration::from_secs(60);
    stage.dress(&Builtin::Aurora.tokens(), Motion::Calm);
    let scenes = play(&mut stage, later, Duration::from_secs(2));
    assert!(scenes.iter().all(|scene| scene.flow.is_none()));
    assert_eq!(stage.next(later + Duration::from_secs(9)), None);
}

/// Neither a job whose folders are not shown, nor one that is over before it could show, nor one
/// that ends twice leaves anything behind.
#[test]
fn jobs_the_light_cannot_show_leave_nothing_behind() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Firefly, Motion::Calm, start);
    let now = start + Duration::from_secs(5);
    stage.work(1, Some(0), None, now);
    assert_eq!(stage.next(now), None);
    stage.progress(1, 0.4);
    stage.work_ended(1, End::Nothing, now);
    stage.work(2, Some(1), Some(1), now);
    stage.work_ended(2, End::Failed, now + ms(20));
    stage.work_ended(2, End::Failed, now + ms(30));
    let scenes = play(&mut stage, now + ms(30), Duration::from_secs(9));
    let warning = rgb(Builtin::Firefly.tokens().color.warning).map(f32::to_bits);
    assert!(scenes.iter().any(|scene| {
        (scene.ripples.iter()).any(|ring| ring.color.map(f32::to_bits) == warning)
    }));
    assert!(scenes.iter().all(|scene| scene.flow.is_none()));
    assert!(stage.works.is_empty() && stage.rings.is_empty());

    // A thousand jobs in a row are a few rings, not a thousand.
    for id in 10..1010 {
        stage.work_ended(id, End::Done, now + Duration::from_secs(20));
    }
    assert!(stage.rings.len() <= 3);
}

#[test]
fn without_motion_a_job_still_shows_how_far_it_is() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Firefly, Motion::Still, start);
    let now = start + Duration::from_secs(5);
    stage.work(1, Some(0), Some(1), now);
    assert!(stage.next(now).is_some());
    stage.progress(1, 0.30);
    let (scene, next) = stage.next(now).expect("a step");
    assert_eq!(scene.flow.and_then(|flow| flow.done), Some(0.30));
    assert_eq!(next, None);
    stage.progress(1, 0.31);
    assert_eq!(stage.next(now), None);
    stage.work_ended(1, End::Done, now);
    let (scene, next) = stage.next(now).expect("it is gone");
    assert_eq!((scene.flow, scene.ripples.len(), next), (None, 0, None));
    assert_eq!(stage.next(now), None);
}

#[test]
fn the_light_goes_out_and_comes_back_when_the_trash_is_emptied() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Deep, Motion::Calm, start);
    let now = start + Duration::from_secs(5);
    let power = |scene: &Scene| scene.panes[0].lights[0].power;
    let full = stage.lights(0, now)[0].power;
    stage.work_ended(3, End::Emptied, now);
    let scenes = play(&mut stage, now, Duration::from_secs(9));
    let least = scenes.iter().map(power).fold(f32::MAX, f32::min);
    assert!(least < 0.2 * full, "{least} {full}");
    assert_eq!(power(scenes.last().expect("one")), full);
    // The ring of what is taken away runs inward.
    let ages: Vec<f32> = scenes
        .iter()
        .filter_map(|s| Some(s.ripples.first()?.age))
        .collect();
    assert!(ages[0] > ages[ages.len() - 1]);
}

#[test]
fn a_hidden_window_has_no_pictures_and_a_shown_one_starts_anew() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Moon, Motion::Flowing, start);
    let now = start + Duration::from_secs(5);
    stage.used(now);
    assert!(stage.next(now).is_some());
    stage.seen(false);
    stage.show(1, None, now);
    assert_eq!(stage.next(now), None);
    stage.seen(true);
    assert!(stage.next(now).is_some());
}

/// The glow goes from pane to pane, and one pane alone can be active.
#[test]
fn the_glow_is_around_the_active_pane() {
    let start = Instant::now();
    let mut stage = stage(Builtin::Firefly, Motion::Calm, start);
    let now = start + Duration::from_secs(5);
    let shares = |scene: &Scene| {
        scene
            .panes
            .iter()
            .map(|pane| pane.active)
            .collect::<Vec<_>>()
    };
    stage.turn_to(1, now);
    let scenes = play(&mut stage, now, Duration::from_secs(2));
    assert_eq!(shares(&scenes[0]), [1.0, 0.0]);
    assert_eq!(shares(scenes.last().expect("one")), [0.0, 1.0]);
    stage.lay_out(1300.0, 820.0, [None, Some(LEFT)]);
    let (scene, _) = stage.next(now + Duration::from_secs(3)).expect("one pane");
    assert_eq!(shares(&scene), [1.0]);
}

/// `front` at `share` over `back`.
fn over(front: Rgba, back: Rgba, share: f32) -> Rgba {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "between two bytes"
    )]
    let mix = |front: u8, back: u8| {
        (f32::from(front) * share + f32::from(back) * (1.0 - share)).round() as u8
    };
    Rgba::rgb(
        mix(front.red, back.red),
        mix(front.green, back.green),
        mix(front.blue, back.blue),
    )
}

/// The lowest contrast that each text has on the glass over the picture of `scene`: of the text
/// and the second text on a pane, on the active one and on the bars beside them; and of the text on
/// the band of a selected item, and on a strip or the item under the pointer, where the second text
/// has its color (`Theme.on-band`).
fn lowest(scene: &Scene, tokens: &Tokens) -> f64 {
    let light = tokens.light.as_ref().expect("a theme of light");
    let picture = paint(scene);
    let (columns, rows) = (picture.width() as usize, picture.height() as usize);
    let bands = light.band(tokens.color.panel, tokens.color.selection);
    let tinted = |color: Rgba, back| over(color, back, f32::from(color.alpha) / 255.0);
    let mut low = f64::MAX;
    for (at, pixel) in picture.as_slice().iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "a few hundred cells a side")]
        let (x, y) = (
            ((at % columns) as f32 + 0.5) * scene.width / columns as f32,
            ((at / columns) as f32 + 0.5) * scene.height / rows as f32,
        );
        let within = |area: Area| {
            (area.x..=area.x + area.width).contains(&x)
                && (area.y..=area.y + area.height).contains(&y)
        };
        let share = if within(LEFT) {
            light.pane_active
        } else if within(RIGHT) {
            light.pane
        } else if (LEFT.x..=RIGHT.x + RIGHT.width).contains(&x) && y > LEFT.y {
            // The gap between the panes: nothing is written there.
            continue;
        } else {
            light.bar
        };
        let under = Rgba::rgb(pixel.r, pixel.g, pixel.b);
        let glass = over(tokens.color.panel, under, share);
        let raised = |back| tinted(tokens.color.raised, back);
        // The most that lies on a bar, and on the head of a pane: a strip with the pointer on one of
        // its buttons.
        low = low.min(contrast(tokens.color.text, raised(raised(glass))));
        // The large number lies on the glass of the panes, under the text.
        let glass = if within(LEFT) || within(RIGHT) {
            over(tokens.color.text, glass, light.number)
        } else {
            glass
        };
        // The second text is the fainter one: the text itself is never less.
        low = low.min(contrast(tokens.color.muted, glass));
        low = low.min(contrast(tokens.color.text, glass));
        if within(LEFT) || within(RIGHT) {
            for color in bands {
                low = low.min(contrast(tokens.color.text, tinted(color, glass)));
            }
        }
        low = low.min(contrast(tokens.color.text, raised(glass)));
    }
    low
}

/// Calls `each` with the pictures of `theme` in which its light is the fullest: whatever kind of items a folder
/// has, while a job runs either way, and while rings run. And with what the picture is of.
fn fullest_scenes(theme: Builtin, mut each: impl FnMut(&Scene, &str)) {
    let kinds = [
        Hue::Folder,
        Hue::Picture,
        Hue::Video,
        Hue::Sound,
        Hue::Document,
        Hue::Code,
        Hue::Archive,
        Hue::Other,
    ];
    let start = Instant::now();
    for (at, kind) in kinds.into_iter().enumerate() {
        let mut stage = stage(theme, Motion::Flowing, start);
        let mut now = start + Duration::from_secs(5);
        let next = kinds[(at + 3) % kinds.len()];
        stage.show(0, Some(sky("/one", &[(kind, 400)])), now);
        stage.show(1, Some(sky("/two", &[(next, 90), (kind, 60)])), now);
        now += FADE;
        // A copy one way, then one the other way, each until it is nearly done.
        for (id, (from, to)) in [(0, 1), (1, 0)].into_iter().enumerate() {
            let id = u32::try_from(id).expect("small");
            stage.work(id, Some(from), Some(to), now);
            stage.progress(id, 0.8);
            now += Duration::from_secs(1);
            for step in 0..24 {
                let Some((scene, _)) = stage.next(now) else {
                    break;
                };
                if step % 6 == 5 {
                    each(&scene, &format!("{theme:?} {kind:?} {id} {step}"));
                }
                now += ms(100);
                if step == 11 {
                    stage.work_ended(id, End::Done, now);
                    stage.turn_to(0, now);
                }
            }
        }
    }
}

/// WCAG's 4.5 : 1 for every text on the glass, over every pixel of the light: whatever kind of
/// items a folder has, while a job runs either way, and while rings run.
#[test]
fn text_on_the_glass_is_readable_over_any_light() {
    std::thread::scope(|scope| {
        for theme in &Builtin::ALL[3..] {
            scope.spawn(move || {
                let tokens = theme.tokens();
                // On what is opaque even in these: menus, dialogs, quick look.
                let faint = contrast(tokens.color.faint, tokens.color.panel);
                assert!(faint >= 4.5, "{theme:?}: {faint:.2}");
                fullest_scenes(*theme, |scene, what| {
                    let low = lowest(scene, &tokens);
                    assert!(low >= 4.5, "{what}: {low:.2}");
                });
            });
        }
    });
}

/// Every color that a row of a list can lie on in `theme`, over the pictures of its light where it has one:
/// the pane, the large number on it, and the ground of the row under the pointer.
fn row_grounds(theme: Builtin) -> HashSet<Rgba> {
    let tokens = theme.tokens();
    let mut grounds = HashSet::new();
    if let Some(light) = &tokens.light {
        fullest_scenes(theme, |scene, _| {
            let picture = paint(scene);
            let (columns, rows) = (picture.width() as usize, picture.height() as usize);
            for (at, pixel) in picture.as_slice().iter().enumerate() {
                #[expect(clippy::cast_precision_loss, reason = "a few hundred cells a side")]
                let (x, y) = (
                    ((at % columns) as f32 + 0.5) * scene.width / columns as f32,
                    ((at / columns) as f32 + 0.5) * scene.height / rows as f32,
                );
                let within = |area: Area| {
                    (area.x..=area.x + area.width).contains(&x)
                        && (area.y..=area.y + area.height).contains(&y)
                };
                let under = Rgba::rgb(pixel.r, pixel.g, pixel.b);
                for (area, share) in [(LEFT, light.pane_active), (RIGHT, light.pane)] {
                    if within(area) {
                        let glass = over(tokens.color.panel, under, share);
                        grounds.insert(glass);
                        grounds.insert(over(tokens.color.text, glass, light.number));
                    }
                }
            }
        });
    } else {
        grounds.insert(tokens.color.panel);
    }
    let raised = tokens.color.raised;
    let share = f32::from(raised.alpha) / 255.0;
    let pointed: Vec<Rgba> = grounds
        .iter()
        .map(|ground| over(raised, *ground, share))
        .collect();
    grounds.extend(pointed);
    grounds
}

/// A name with a label reads in every theme, with each of the seven colors behind it, over every pixel that a
/// row can lie on, also where the color fades out; and the color shows, but for high contrast, where the
/// number of the label tells it.
#[test]
fn names_are_readable_on_every_stain() {
    std::thread::scope(|scope| {
        for theme in &Builtin::ALL {
            scope.spawn(move || {
                let tokens = theme.tokens();
                let strength = stain_strength(&tokens);
                if *theme == Builtin::HighContrast {
                    assert!(strength <= 0.0, "{strength}");
                    return;
                }
                assert!(strength >= 0.12, "{theme:?}: {strength}");
                let (grounds, veil) = (row_grounds(*theme), stain_veil(&tokens));
                for label in Label::ALL {
                    for share in [1.0, 0.5, 0.25] {
                        let stained = |ground| {
                            let veiled = over(tokens.color.panel, ground, veil);
                            over(over(label_color(label), veiled, strength), ground, share)
                        };
                        let low = grounds
                            .iter()
                            .map(|ground| contrast(tokens.color.text, stained(*ground)))
                            .fold(f64::MAX, f64::min);
                        assert!(
                            low >= 4.5,
                            "{theme:?} {label:?} {strength} x {share}: {low:.2}"
                        );
                    }
                }
            });
        }
    });
}

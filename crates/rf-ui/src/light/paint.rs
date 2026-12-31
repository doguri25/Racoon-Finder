//! Draws the light behind the panes: a small picture that the window stretches over its whole
//! face. Everything here is a plain function of a [`Scene`]; what the scene is at a moment is
//! [`super::stage`]'s to say.
//!
//! Places and lengths are the window's, in logical pixels.

use slint::{Rgb8Pixel, SharedPixelBuffer};

/// How many lights a pane has. One that is not needed has no power.
pub const LIGHTS: usize = 6;
/// The side of a cell of the picture in a window of common size, in the window's pixels.
const CELL: f32 = 6.0;
/// The most cells a picture has: a larger window has larger cells.
const MOST_CELLS: f32 = 30_000.0;
/// How far the glow of the active pane reaches past its edge.
const GLOW: f32 = 34.0;

/// A color as the painter mixes it: 0 to 255 a channel.
pub type Rgb = [f32; 3];

/// A place in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    /// Its middle.
    #[must_use]
    pub fn middle(self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// This place with `by` more on every side.
    fn grown(self, by: f32) -> Area {
        Area {
            x: self.x - by,
            y: self.y - by,
            width: self.width + 2.0 * by,
            height: self.height + 2.0 * by,
        }
    }

    /// How far a point is outside the edge; below 0 inside it.
    fn outside(self, x: f32, y: f32) -> f32 {
        let across = (self.x - x).max(x - self.x - self.width);
        let down = (self.y - y).max(y - self.y - self.height);
        if across > 0.0 && down > 0.0 {
            across.hypot(down)
        } else {
            across.max(down)
        }
    }

    /// [`Area::outside`] of the same place with round corners.
    fn outside_round(self, x: f32, y: f32, radius: f32) -> f32 {
        let radius = radius.min(self.width / 2.0).min(self.height / 2.0).max(0.0);
        self.grown(-radius).outside(x, y) - radius
    }
}

/// One soft light. Its place and its reach are shares of its pane, so that it stays where it is in
/// the pane when the window changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Light {
    pub x: f32,
    pub y: f32,
    pub reach_x: f32,
    pub reach_y: f32,
    pub color: Rgb,
    /// 0 to 1.
    pub power: f32,
    /// Where in its slow sway it is at the start, in turns.
    pub phase: f32,
}

/// A small light that drifts and glimmers, like a firefly: an item of the folder. Its place is a
/// share of its pane, as a [`Light`]'s is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mote {
    pub x: f32,
    pub y: f32,
    /// How far it shines, in the window's pixels.
    pub reach: f32,
    pub color: Rgb,
    /// 0 to 1.
    pub power: f32,
    /// Where in its drift and its glimmer it is at the start, in turns.
    pub phase: f32,
}

/// The light of one pane.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneLight {
    pub area: Area,
    pub lights: [Light; LIGHTS],
    pub motes: Vec<Mote>,
    /// How much it is the active one: 0 to 1.
    pub active: f32,
}

/// Light that flows from one pane to another while a job copies or moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flow {
    /// Where it comes from; none where that folder is not shown: then it only rises in the target.
    pub from: Option<Area>,
    pub to: Area,
    /// 0 to 1.
    pub strength: f32,
    /// How much of the job is done, from 0 to 1: the light rises that high in the target pane.
    pub done: Option<f32>,
}

/// A ring of light that runs outward once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ripple {
    pub at: (f32, f32),
    /// 0 as it starts, 1 as it is gone.
    pub age: f32,
    pub color: Rgb,
}

/// The colors a scene is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paints {
    /// What is there without any light.
    pub ground: Rgb,
    /// Around the active pane, from one corner to the other.
    pub glow: [Rgb; 3],
    /// The light that flows from pane to pane and rises in the target, from one end to the other.
    pub stream: [Rgb; 3],
    /// How strong the glow is.
    pub glow_power: f32,
    /// How strong the far lights at the window's corners are.
    pub wash: f32,
    /// How strong the curtains are that hang over a pane's strongest lights.
    pub curtains: f32,
    /// How strong the two beams are that cross the window. The window draws the beams, thinner
    /// than a cell; here is the light around them.
    pub beams: f32,
    /// Whether small lights fly along the stream of a job.
    pub sparks: bool,
    /// How round the corners of the panes are.
    pub radius: f32,
}

/// What is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub width: f32,
    pub height: f32,
    pub paints: Paints,
    pub panes: Vec<PaneLight>,
    pub flow: Option<Flow>,
    pub ripples: Vec<Ripple>,
    /// How long the lights have moved, in seconds.
    pub time: f32,
}

/// The cells of a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    columns: usize,
    rows: usize,
    /// The size of a cell in the window's pixels.
    across: f32,
    down: f32,
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a picture of a few hundred cells a side"
)]
impl Grid {
    fn of(width: f32, height: f32) -> Grid {
        let (width, height) = (width.clamp(1.0, 32_768.0), height.clamp(1.0, 32_768.0));
        let cell = CELL.max((width * height / MOST_CELLS).sqrt());
        let columns = ((width / cell).ceil() as usize).max(2);
        let rows = ((height / cell).ceil() as usize).max(2);
        Grid {
            columns,
            rows,
            across: width / columns as f32,
            down: height / rows as f32,
        }
    }

    /// Calls `each` with every cell whose middle may lie in `area`, and that middle.
    fn cells(self, area: Area, mut each: impl FnMut(usize, f32, f32)) {
        let first = |at: f32, size: f32| (at / size).floor().max(0.0) as usize;
        let last =
            |at: f32, size: f32, count: usize| ((at / size).ceil().max(0.0) as usize).min(count);
        let columns =
            first(area.x, self.across)..last(area.x + area.width, self.across, self.columns);
        let rows = first(area.y, self.down)..last(area.y + area.height, self.down, self.rows);
        for row in rows {
            let y = (row as f32 + 0.5) * self.down;
            for column in columns.clone() {
                each(
                    row * self.columns + column,
                    (column as f32 + 0.5) * self.across,
                    y,
                );
            }
        }
    }
}

/// From 0 at `from` to 1 at `to`, softly at both ends.
fn soft(from: f32, to: f32, at: f32) -> f32 {
    let share = ((at - from) / (to - from)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// Moves `under` towards `color` by `share`.
fn mix(under: &mut Rgb, color: Rgb, share: f32) {
    for (channel, target) in under.iter_mut().zip(color) {
        *channel += (target - *channel) * share;
    }
}

/// The color at `at` (0 to 1) of a run of three.
fn along(run: [Rgb; 3], at: f32) -> Rgb {
    let at = at.clamp(0.0, 1.0) * 2.0;
    let (mut color, next, share) = if at < 1.0 {
        (run[0], run[1], at)
    } else {
        (run[1], run[2], at - 1.0)
    };
    mix(&mut color, next, share);
    color
}

/// Where a light is now and how far it reaches, in the window's pixels.
fn placed(light: &Light, area: Area, time: f32) -> (f32, f32, f32, f32) {
    // Each sways on its own slow way (26 to 41 seconds), and all are where they started again.
    let turn = std::f32::consts::TAU;
    let slow = 26.0 + 15.0 * light.phase;
    let sway = (turn * (time / slow + light.phase)).sin() - (turn * light.phase).sin();
    let rise =
        (turn * (time / (slow + 7.0) + light.phase * 3.0)).cos() - (turn * light.phase * 3.0).cos();
    (
        area.x + area.width * (light.x + 0.06 * sway),
        area.y + area.height * (light.y + 0.045 * rise),
        area.width * light.reach_x + 80.0,
        area.height * light.reach_y + 60.0,
    )
}

/// The far lights that every scene has, at two corners of the window: what lies beside the panes
/// (the tree, the preview) is not without light.
fn draw_wash(cells: &mut [Rgb], grid: Grid, scene: &Scene) {
    let power = scene.paints.wash;
    let (width, height) = (scene.width, scene.height);
    let slow = (scene.time * 0.05).sin();
    for (x, y, color) in [
        (0.0, height * (0.98 + 0.05 * slow), scene.paints.glow[1]),
        (width, height * (0.9 - 0.05 * slow), scene.paints.glow[2]),
        (width * 0.94, 0.0, scene.paints.glow[0]),
    ] {
        let (reach_x, reach_y) = (width * 0.42, height * 0.62);
        let around = Area {
            x: x - reach_x,
            y: y - reach_y,
            width: 2.0 * reach_x,
            height: 2.0 * reach_y,
        };
        grid.cells(around, |cell, at_x, at_y| {
            let far = ((at_x - x) / reach_x).hypot((at_y - y) / reach_y);
            mix(&mut cells[cell], color, power * (1.0 - soft(0.0, 1.0, far)));
        });
    }
}

/// The lights of a pane.
fn draw_lights(cells: &mut [Rgb], grid: Grid, scene: &Scene, pane: &PaneLight) {
    for light in pane.lights.iter().rev().filter(|light| light.power > 0.004) {
        let (x, y, reach_x, reach_y) = placed(light, pane.area, scene.time);
        let around = Area {
            x: x - reach_x - 20.0,
            y: y - reach_y - 20.0,
            width: 2.0 * reach_x + 40.0,
            height: 2.0 * reach_y + 40.0,
        };
        grid.cells(around, |cell, at_x, at_y| {
            // Its edge waves a little: a round spot would look like a lamp.
            let across = at_x + 16.0 * (at_y * 0.0071 + light.phase * 6.0).sin() - x;
            let down = at_y + 16.0 * (at_x * 0.0058).sin() - y;
            let far = (across / reach_x).hypot(down / reach_y);
            if far < 1.0 {
                mix(
                    &mut cells[cell],
                    light.color,
                    light.power * (1.0 - soft(0.16, 1.0, far)),
                );
            }
        });
    }
}

/// The curtains of a pane, which hang from above the window over its strongest lights.
fn draw_curtains(cells: &mut [Rgb], grid: Grid, scene: &Scene, pane: &PaneLight) {
    if scene.paints.curtains <= 0.0 {
        return;
    }
    for light in pane.lights.iter().take(3) {
        let (x, ..) = placed(light, pane.area, scene.time);
        let hem = Area {
            x: x - 190.0,
            y: 0.0,
            width: 380.0,
            height: scene.height * 0.8,
        };
        let power = scene.paints.curtains * light.power;
        let turn = light.phase * 6.0;
        grid.cells(hem, |cell, at_x, at_y| {
            let fold = 22.0 * (at_y * 0.0062 - scene.time * 0.13 + turn).sin();
            let across = at_x + fold - x;
            let down = at_y / hem.height;
            // In pleats, and torn at its foot.
            let pleat = 0.72 + 0.28 * (across * 0.062 + 2.0 * (at_y * 0.004 + turn).sin()).sin();
            let foot = 0.62 + 0.3 * (across * 0.021 + turn * 2.0 + scene.time * 0.11).sin();
            let share = (1.0 - soft(0.1, 1.0, across.abs() / 168.0))
                * (1.0 - soft(foot * 0.35, foot, down));
            if share > 0.0 {
                mix(&mut cells[cell], light.color, power * share * pleat);
            }
        });
    }
}

/// Where the two beams run, from one end to the other, as shares of the window: `ui/app.slint`
/// draws them there.
pub const BEAMS: [[(f32, f32); 2]; 2] = [
    [(-0.03, 0.854), (0.477, 0.451)],
    [(0.538, 0.78), (1.046, 0.378)],
];

/// The light around the two beams.
fn draw_beams(cells: &mut [Rgb], grid: Grid, scene: &Scene) {
    const REACH: f32 = 46.0;
    let power = 0.3 * scene.paints.beams;
    if power <= 0.0 {
        return;
    }
    for beam in BEAMS {
        let [from, to] = beam.map(|(x, y)| (x * scene.width, y * scene.height));
        let (run_x, run_y) = (to.0 - from.0, to.1 - from.1);
        let length = run_x.hypot(run_y).max(1.0);
        let around = Area {
            x: from.0.min(to.0),
            y: from.1.min(to.1),
            width: run_x.abs(),
            height: run_y.abs(),
        };
        grid.cells(around.grown(REACH), |cell, x, y| {
            let (off_x, off_y) = (x - from.0, y - from.1);
            let run = (off_x * run_x + off_y * run_y) / (length * length);
            let side = (off_x * run_y - off_y * run_x).abs() / length;
            // Gone at its two ends, as the beam is.
            let share =
                (1.0 - soft(0.0, REACH, side)) * soft(0.0, 0.3, run) * soft(0.0, 0.3, 1.0 - run);
            if share > 0.0 {
                mix(&mut cells[cell], [255.0; 3], power * share);
            }
        });
    }
}

/// The glow around the active pane.
fn draw_glow(cells: &mut [Rgb], grid: Grid, scene: &Scene, pane: &PaneLight) {
    let power = pane.active * scene.paints.glow_power;
    if power <= 0.004 {
        return;
    }
    let area = pane.area;
    grid.cells(area.grown(GLOW), |cell, x, y| {
        let out = area.outside_round(x, y, scene.paints.radius);
        let share = if out > 0.0 {
            1.0 - soft(0.0, GLOW, out)
        } else {
            // A little of it shines in under the glass.
            0.45 * (1.0 - soft(0.0, 26.0, -out))
        };
        if share > 0.0 {
            let run = f32::midpoint(
                (x - area.x) / area.width.max(1.0),
                (y - area.y) / area.height.max(1.0),
            );
            mix(
                &mut cells[cell],
                along(scene.paints.glow, run),
                power * share,
            );
        }
    });
}

/// Draws one small light at `x`, `y` of the window.
fn draw_mote(
    cells: &mut [Rgb],
    grid: Grid,
    (x, y): (f32, f32),
    reach: f32,
    color: Rgb,
    power: f32,
) {
    // No smaller than the cells can show: else it would blink as it goes from one to the next.
    let reach = reach.max(1.6 * grid.across.max(grid.down));
    let around = Area {
        x: x - reach,
        y: y - reach,
        width: 2.0 * reach,
        height: 2.0 * reach,
    };
    grid.cells(around, |cell, at_x, at_y| {
        let far = (at_x - x).hypot(at_y - y) / reach;
        if far < 1.0 {
            let left = 1.0 - far * far;
            mix(&mut cells[cell], color, power * left * left);
        }
    });
}

/// Draws one small light that flies: its head at `head`, and behind it to `tail` what it leaves,
/// thinner and fainter.
fn draw_comet(
    cells: &mut [Rgb],
    grid: Grid,
    head: (f32, f32),
    tail: (f32, f32),
    reach: f32,
    color: Rgb,
    power: f32,
) {
    let reach = reach.max(1.6 * grid.across.max(grid.down));
    let (along_x, along_y) = (tail.0 - head.0, tail.1 - head.1);
    let length = (along_x * along_x + along_y * along_y).max(1.0);
    let around = Area {
        x: head.0.min(tail.0),
        y: head.1.min(tail.1),
        width: along_x.abs(),
        height: along_y.abs(),
    };
    grid.cells(around.grown(reach), |cell, x, y| {
        let behind = (((x - head.0) * along_x + (y - head.1) * along_y) / length).clamp(0.0, 1.0);
        let off = (x - head.0 - behind * along_x).hypot(y - head.1 - behind * along_y);
        let left = 1.0 - behind;
        let far = off / (reach * (0.45 + 0.55 * left));
        if far < 1.0 {
            let near = 1.0 - far * far;
            mix(&mut cells[cell], color, power * near * near * left * left);
        }
    });
}

/// The small lights of a pane, each on its own way.
fn draw_motes(cells: &mut [Rgb], grid: Grid, scene: &Scene, pane: &PaneLight) {
    let turn = std::f32::consts::TAU;
    let time = scene.time;
    for mote in &pane.motes {
        // It drifts in a slow loop of some 20 pixels (17 to 29 seconds), and glimmers every 4 to 9.
        let slow = 17.0 + 12.0 * mote.phase;
        let way = turn * (time / slow + mote.phase * 5.0);
        let start = turn * mote.phase * 5.0;
        let at = (
            pane.area.x + pane.area.width * mote.x + 22.0 * (way.sin() - start.sin()),
            pane.area.y
                + pane.area.height * mote.y
                + 15.0 * ((1.7 * way).cos() - (1.7 * start).cos()),
        );
        let glimmer =
            0.68 + 0.32 * (turn * (time / (4.0 + 5.0 * mote.phase) + mote.phase * 9.0)).sin();
        draw_mote(
            cells,
            grid,
            at,
            mote.reach,
            mote.color,
            mote.power * glimmer,
        );
    }
}

/// The stream from one pane to the other, and the light that rises in the target.
fn draw_flow(cells: &mut [Rgb], grid: Grid, scene: &Scene, flow: &Flow) {
    if let Some(source) = flow.from {
        draw_stream(cells, grid, scene, flow, source);
    }
    let Some(done) = flow.done else { return };
    let (area, time) = (flow.to, scene.time);
    let level = area.y + area.height * (1.0 - done.clamp(0.0, 1.0));
    grid.cells(area, |cell, x, y| {
        let wave = 7.0 * (x * 0.021 + time * 1.3).sin() + 4.0 * (x * 0.047 - time * 1.9).sin();
        let deep = y - level - wave;
        let full = 0.38 * soft(-10.0, 26.0, deep);
        let edge = 0.42 * (-(deep / 12.0) * (deep / 12.0)).exp();
        let run = ((x - area.x) / area.width.max(1.0)).clamp(0.0, 1.0);
        let color = along(scene.paints.stream, run);
        let inside = 1.0 - soft(-3.0, 3.0, area.outside_round(x, y, scene.paints.radius));
        mix(
            &mut cells[cell],
            color,
            flow.strength * inside * (full + edge),
        );
    });
}

/// The stream of [`draw_flow`], from the pane at `source`: a ribbon that waves, and in a theme of
/// small lights a fainter one with those that fly along it. Both go the way the files go.
fn draw_stream(cells: &mut [Rgb], grid: Grid, scene: &Scene, flow: &Flow, source: Area) {
    let (from, to) = (source.middle(), flow.to.middle());
    let forward = to.0 >= from.0;
    let (left, right) = (from.0.min(to.0), from.0.max(to.0));
    let length = (right - left).max(1.0);
    let band = Area {
        x: left - 60.0,
        y: from.1.min(to.1) - 130.0,
        width: length + 120.0,
        height: (to.1 - from.1).abs() + 260.0,
    };
    let time = scene.time;
    let line = |run: f32| {
        from.1
            + (to.1 - from.1) * run
            + 34.0 * (run * 7.0 - time * 1.1).sin()
            + 14.0 * (run * 15.0 - time * 1.7).sin()
    };
    // Between the panes nothing is written: there it is at its brightest.
    let open = |x: f32, y: f32| source.outside(x, y).min(flow.to.outside(x, y)) > 0.0;
    grid.cells(band, |cell, x, y| {
        let run = ((x - left) / length).clamp(0.0, 1.0);
        let run = if forward { run } else { 1.0 - run };
        let side = 1.0 - soft(8.0, 92.0, (y - line(run)).abs());
        if side <= 0.0 {
            return;
        }
        let ends = soft(-60.0, 90.0, x - left) * soft(-60.0, 90.0, right - x);
        let full = match (scene.paints.sparks, open(x, y)) {
            (true, true) => 0.8,
            (true, false) => 0.4,
            (false, true) => 0.95,
            (false, false) => 0.68,
        };
        // Brighter places run along the ribbon.
        let bead = if scene.paints.sparks {
            1.0
        } else {
            0.78 + 0.22 * (std::f32::consts::TAU * (run * 3.0 - time * 0.55)).cos()
        };
        let share = flow.strength * side * ends * bead * full;
        mix(&mut cells[cell], along(scene.paints.stream, run), share);
    });
    if scene.paints.sparks {
        draw_sparks(cells, grid, scene, flow.strength, (from, to), line, open);
    }
}

/// The small lights that fly along the stream `from` one place `to` another, on the way that
/// `line` says; where it is `open`, no text is under them.
fn draw_sparks(
    cells: &mut [Rgb],
    grid: Grid,
    scene: &Scene,
    strength: f32,
    (from, to): ((f32, f32), (f32, f32)),
    line: impl Fn(f32) -> f32,
    open: impl Fn(f32, f32) -> bool,
) {
    const FLYING: u8 = 22;
    let time = scene.time;
    // On a dark ground a light is whiter than its color; on a light one that would hide it.
    let white = if scene.paints.ground.iter().sum::<f32>() < 384.0 {
        0.25
    } else {
        0.0
    };
    for number in 0..FLYING {
        let number = f32::from(number);
        // Each has its own place in the band, its own pace and its own moment.
        let own = (number * 0.618_034).fract();
        let moment = (number * 0.754_878).fract();
        let run = (moment + time * (0.16 + 0.12 * own)).fract();
        let place = |run: f32| {
            (
                from.0 + (to.0 - from.0) * run,
                line(run) + 170.0 * (own - 0.5),
            )
        };
        let head = place(run);
        let tail = place((run - 0.07 - 0.06 * own).max(0.0));
        let ends = soft(0.0, 0.1, run) * soft(0.0, 0.1, 1.0 - run);
        let mut color = along(scene.paints.stream, run);
        mix(&mut color, [255.0; 3], white);
        let power = strength * ends * if open(head.0, head.1) { 1.0 } else { 0.86 };
        draw_comet(cells, grid, head, tail, 12.0 + 8.0 * own, color, power);
    }
}

/// A ring that runs outward, thin in front and trailing behind.
fn draw_ripple(cells: &mut [Rgb], grid: Grid, scene: &Scene, ripple: &Ripple) {
    let left = 1.0 - ripple.age.clamp(0.0, 1.0);
    let radius = 20.0 + scene.width.max(scene.height) * 0.75 * (1.0 - left * left);
    let power = (ripple.age / 0.12).min(1.0) * left.powf(1.2);
    if power <= 0.004 {
        return;
    }
    let whole = Area {
        x: 0.0,
        y: 0.0,
        width: scene.width,
        height: scene.height,
    };
    grid.cells(whole, |cell, x, y| {
        let off = (x - ripple.at.0).hypot(y - ripple.at.1) - radius;
        let thick = if off > 0.0 {
            24.0
        } else {
            54.0 + radius * 0.16
        };
        let ring = (-(off / thick) * (off / thick)).exp();
        if ring > 0.01 {
            mix(&mut cells[cell], ripple.color, 0.55 * power * ring);
        }
    });
}

/// Draws a scene. The picture is smaller than the window and to be stretched over it.
#[must_use]
pub fn paint(scene: &Scene) -> SharedPixelBuffer<Rgb8Pixel> {
    let grid = Grid::of(scene.width, scene.height);
    let mut cells = vec![scene.paints.ground; grid.columns * grid.rows];
    draw_wash(&mut cells, grid, scene);
    for pane in &scene.panes {
        draw_lights(&mut cells, grid, scene, pane);
        draw_curtains(&mut cells, grid, scene, pane);
    }
    draw_beams(&mut cells, grid, scene);
    for pane in &scene.panes {
        draw_motes(&mut cells, grid, scene, pane);
        draw_glow(&mut cells, grid, scene, pane);
    }
    if let Some(flow) = scene.flow.as_ref().filter(|flow| flow.strength > 0.004) {
        draw_flow(&mut cells, grid, scene, flow);
    }
    for ripple in &scene.ripples {
        draw_ripple(&mut cells, grid, scene, ripple);
    }
    picture(&cells, grid)
}

/// The cells as a picture of whole numbers.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a picture of a few hundred cells a side; a channel is held to 0 to 255"
)]
fn picture(cells: &[Rgb], grid: Grid) -> SharedPixelBuffer<Rgb8Pixel> {
    let mut buffer = SharedPixelBuffer::new(grid.columns as u32, grid.rows as u32);
    for (at, (pixel, cell)) in buffer.make_mut_slice().iter_mut().zip(cells).enumerate() {
        // Less than one step up or down, always the same at one place: no bands show where a
        // color changes slowly, and nothing flickers.
        let (x, y) = ((at % grid.columns) as f32, (at / grid.columns) as f32);
        let grain = (52.982_918 * (0.067_110_56 * x + 0.005_837_15 * y).fract()).fract() - 0.5;
        let whole = |channel: f32| (channel + grain).round().clamp(0.0, 255.0) as u8;
        *pixel = Rgb8Pixel::new(whole(cell[0]), whole(cell[1]), whole(cell[2]));
    }
    buffer
}

/// `picture` with `times` as many cells each way, softly between those it has. For the renderer
/// that draws the cells of a small picture as squares ([`crate::ui_bridge::blends`]).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a picture of a few hundred cells a side; between two bytes"
)]
#[must_use]
pub fn enlarged(
    picture: &SharedPixelBuffer<Rgb8Pixel>,
    times: u32,
) -> SharedPixelBuffer<Rgb8Pixel> {
    let times = times.max(1);
    let (columns, rows) = (picture.width() as usize, picture.height() as usize);
    let mut large = SharedPixelBuffer::new(picture.width() * times, picture.height() * times);
    let cells = picture.as_slice();
    let step = times as usize;
    // The two cells beside a place, and how far it is from the first to the second.
    let beside = |at: usize, count: usize| {
        let place = ((at as f32 + 0.5) / step as f32 - 0.5).clamp(0.0, count as f32 - 1.0);
        let first = place as usize;
        (first, (first + 1).min(count - 1), place - first as f32)
    };
    let across: Vec<_> = (0..columns * step).map(|at| beside(at, columns)).collect();
    let line = |row: usize| -> Vec<Rgb> {
        let cells = &cells[row * columns..][..columns];
        let cell = |at: usize| [cells[at].r, cells[at].g, cells[at].b].map(f32::from);
        let between = across.iter().map(|(first, second, share)| {
            let mut color = cell(*first);
            mix(&mut color, cell(*second), *share);
            color
        });
        between.collect()
    };
    let mut lines = (usize::MAX, Vec::new(), Vec::new());
    for (at, pixels) in large
        .make_mut_slice()
        .chunks_mut(columns * step)
        .enumerate()
    {
        let (first, second, share) = beside(at, rows);
        if lines.0 != first {
            lines = (first, line(first), line(second));
        }
        for ((pixel, above), below) in pixels.iter_mut().zip(&lines.1).zip(&lines.2) {
            let mut color = *above;
            mix(&mut color, *below, share);
            *pixel = Rgb8Pixel::new(
                color[0].round() as u8,
                color[1].round() as u8,
                color[2].round() as u8,
            );
        }
    }
    large
}

//! What drawing a drawing takes, told before it is drawn.
//!
//! A few lines of SVG can ask for gigabytes: every see-through group is painted on a layer as large
//! as itself before it is laid on what is below, and groups are inside groups. A pattern or a mask
//! is painted again wherever it is used, and one used ten times by another that is used ten times
//! soon takes hours. The renderer cannot be stopped once it paints, so the parsed drawing is walked
//! as the renderer walks it, adding up the memory it holds at once and the pixels it touches. The
//! walk ends as soon as either is over its bound, which keeps the walk itself short.

use resvg::tiny_skia::{Rect, Transform};
use resvg::usvg::filter::{Filter, Kind};
use resvg::usvg::{ClipPath, Group, Image, ImageKind, Mask, Node, Paint, Path, Pattern, Tree};

/// It takes more than it may.
#[derive(Debug)]
pub struct Heavy;

/// What painting a drawing may take.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// The most bytes of layers at once.
    pub held: f64,
    /// The most pixels touched, one over another counted each time: some 200 million a second.
    pub work: f64,
}

/// What an element takes besides its pixels.
const ELEMENT: f64 = 200.0;
/// How much more a pixel of a filter takes than one of a plain colour.
const FILTERED: f64 = 20.0;
/// The most dashes the renderer cuts a line into, and what each takes.
const DASHES: f64 = 1_000_000.0;
const DASH: f64 = 50.0;

/// Whether `tree`, drawn at `scale` on a canvas of `width` × `height`, keeps to `budget`.
pub fn check(
    tree: &Tree,
    scale: f32,
    (width, height): (u32, u32),
    budget: Budget,
) -> Result<(), Heavy> {
    let canvas = Area {
        width: f64::from(width),
        height: f64::from(height),
    };
    let mut meter = Meter {
        canvas,
        budget,
        held: 0.0,
        work: 0.0,
    };
    meter.children(tree.root(), Transform::from_scale(scale, scale), canvas)
}

/// The size of a part of the picture in pixels.
#[derive(Clone, Copy)]
struct Area {
    width: f64,
    height: f64,
}

impl Area {
    fn pixels(self) -> f64 {
        self.width * self.height
    }

    /// The part of `self` that something of this size can cover at most.
    fn at_most(self, width: f32, height: f32) -> Area {
        Area {
            width: f64::from(width).min(self.width),
            height: f64::from(height).min(self.height),
        }
    }
}

struct Meter {
    canvas: Area,
    budget: Budget,
    held: f64,
    work: f64,
}

impl Meter {
    fn spend(&mut self, work: f64) -> Result<(), Heavy> {
        self.work += work;
        // Written so that a number that is none is over too.
        if self.work <= self.budget.work {
            Ok(())
        } else {
            Err(Heavy)
        }
    }

    /// Does `work` with `layers` layers of `area` held.
    fn holding(
        &mut self,
        layers: f64,
        area: Area,
        work: impl FnOnce(&mut Self) -> Result<(), Heavy>,
    ) -> Result<(), Heavy> {
        let bytes = area.pixels() * 4.0 * layers;
        self.held += bytes;
        if self.held > self.budget.held {
            return Err(Heavy);
        }
        self.spend(area.pixels() * layers)?;
        work(self)?;
        self.held -= bytes;
        Ok(())
    }

    /// The group `group`, painted with `ts` on a layer of the size `on`.
    fn group(&mut self, group: &Group, ts: Transform, on: Area) -> Result<(), Heavy> {
        let ts = ts.pre_concat(group.transform());
        if !group.should_isolate() {
            return self.children(group, ts, on);
        }
        self.spend(ELEMENT)?;
        let Some(size) = group.layer_bounding_box().transform(ts) else {
            return Ok(());
        };
        // The renderer keeps a layer to five times the canvas.
        let most = Area {
            width: self.canvas.width * 5.0,
            height: self.canvas.height * 5.0,
        };
        let layer = most.at_most(size.width() + 4.0, size.height() + 4.0);
        self.holding(1.0, layer, |meter| {
            meter.children(group, ts, layer)?;
            for filter in group.filters() {
                meter.filter(filter, ts, layer)?;
            }
            if let Some(clip) = group.clip_path() {
                meter.clip(clip, ts, layer)?;
            }
            if let Some(mask) = group.mask() {
                meter.mask(mask, ts, layer)?;
            }
            Ok(())
        })
    }

    fn children(&mut self, group: &Group, ts: Transform, on: Area) -> Result<(), Heavy> {
        for node in group.children() {
            match node {
                Node::Group(group) => self.group(group, ts, on)?,
                Node::Path(path) => self.path(path, ts, on)?,
                Node::Image(image) => self.image(image, ts, on)?,
                Node::Text(text) => self.group(text.flattened(), ts, on)?,
            }
        }
        Ok(())
    }

    fn path(&mut self, path: &Path, ts: Transform, on: Area) -> Result<(), Heavy> {
        self.spend(ELEMENT)?;
        if !path.is_visible() {
            return Ok(());
        }
        if let Some(fill) = path.fill() {
            self.spend(covered(path.bounding_box(), ts, on).pixels())?;
            self.paint(fill.paint(), ts)?;
        }
        if let Some(stroke) = path.stroke() {
            let bounds = path.stroke_bounding_box();
            let area = covered(bounds, ts, on);
            // A line covers what its length and width do, which is little of what it goes around.
            let (across, down) = ts.get_scale();
            let width = f64::from(stroke.width().get() * across.max(down)).max(1.0);
            let steps = f64::from(u32::try_from(path.data().len()).unwrap_or(u32::MAX));
            let length = (area.width + area.height) * steps;
            self.spend(area.pixels().min(length * width))?;
            if let Some(dashes) = stroke.dasharray() {
                let step = f64::from(dashes.iter().sum::<f32>()).max(f64::MIN_POSITIVE);
                let length = f64::from(bounds.width() + bounds.height()) * steps;
                let pairs = f64::from(u32::try_from(dashes.len()).unwrap_or(u32::MAX)) / 2.0;
                self.spend((length / step * pairs).min(DASHES) * DASH)?;
            }
            self.paint(stroke.paint(), ts)?;
        }
        Ok(())
    }

    fn paint(&mut self, paint: &Paint, ts: Transform) -> Result<(), Heavy> {
        match paint {
            Paint::Pattern(pattern) => self.pattern(pattern, ts),
            Paint::Color(_) | Paint::LinearGradient(_) | Paint::RadialGradient(_) => Ok(()),
        }
    }

    /// A pattern is painted on a layer as large as one tile of it, however large that is.
    fn pattern(&mut self, pattern: &Pattern, ts: Transform) -> Result<(), Heavy> {
        let (across, down) = ts.pre_concat(pattern.transform()).get_scale();
        let tile = Area {
            width: f64::from(pattern.rect().width() * across),
            height: f64::from(pattern.rect().height() * down),
        };
        self.holding(1.0, tile, |meter| {
            meter.children(pattern.root(), Transform::from_scale(across, down), tile)
        })
    }

    fn image(&mut self, image: &Image, ts: Transform, on: Area) -> Result<(), Heavy> {
        self.spend(ELEMENT)?;
        if !image.is_visible() {
            return Ok(());
        }
        if let ImageKind::SVG(tree) = image.kind() {
            // The layer it is painted on is its canvas.
            return self.holding(1.0, on, |meter| {
                let canvas = std::mem::replace(&mut meter.canvas, on);
                meter.children(tree.root(), ts, on)?;
                meter.canvas = canvas;
                Ok(())
            });
        }
        // It is decoded anew each time: its pixels, and the layer they are turned into.
        let own = Area {
            width: f64::from(image.size().width()),
            height: f64::from(image.size().height()),
        };
        self.holding(2.0, own, |meter| {
            meter.spend(covered(image.bounding_box(), ts, on).pixels())
        })
    }

    fn mask(&mut self, mask: &Mask, ts: Transform, on: Area) -> Result<(), Heavy> {
        self.holding(2.0, on, |meter| {
            meter.children(mask.root(), ts, on)?;
            mask.mask().map_or(Ok(()), |mask| meter.mask(mask, ts, on))
        })
    }

    fn clip(&mut self, clip: &ClipPath, ts: Transform, on: Area) -> Result<(), Heavy> {
        let ts = ts.pre_concat(clip.transform());
        self.holding(2.0, on, |meter| {
            meter.clipped(clip.root(), ts, on)?;
            clip.clip_path()
                .map_or(Ok(()), |clip| meter.clip(clip, ts, on))
        })
    }

    /// The shapes of a clip: a group among them has no layer unless it is clipped itself, and then
    /// one as large as `on`.
    fn clipped(&mut self, group: &Group, ts: Transform, on: Area) -> Result<(), Heavy> {
        for node in group.children() {
            match node {
                Node::Path(path) => self.path(path, ts, on)?,
                Node::Text(text) => self.clipped(text.flattened(), ts, on)?,
                Node::Group(group) => {
                    self.spend(ELEMENT)?;
                    let ts = ts.pre_concat(group.transform());
                    if let Some(clip) = group.clip_path() {
                        self.holding(1.0, on, |meter| {
                            meter.clipped(group, ts, on)?;
                            meter.clip(clip, ts, on)
                        })?;
                    } else {
                        self.clipped(group, ts, on)?;
                    }
                }
                Node::Image(_) => self.spend(ELEMENT)?,
            }
        }
        Ok(())
    }

    /// Each step of a filter gives a layer that is kept until the last one.
    fn filter(&mut self, filter: &Filter, ts: Transform, on: Area) -> Result<(), Heavy> {
        let steps = f64::from(u32::try_from(filter.primitives().len()).unwrap_or(u32::MAX));
        self.holding(steps + 3.0, on, |meter| {
            for step in filter.primitives() {
                let each = match step.kind() {
                    // These look at the pixels around each pixel.
                    Kind::ConvolveMatrix(around) => {
                        f64::from(around.matrix().columns()) * f64::from(around.matrix().rows())
                    }
                    Kind::Morphology(around) => {
                        let (across, down) = ts.get_scale();
                        let wide = around.radius_x().get() * across * 2.0 + 2.0;
                        let high = around.radius_y().get() * down * 2.0 + 2.0;
                        on.at_most(wide, high).pixels()
                    }
                    Kind::Turbulence(noise) => 10.0 * f64::from(noise.num_octaves().max(1)),
                    Kind::Image(image) => {
                        meter.children(image.root(), ts, on)?;
                        1.0
                    }
                    _ => 1.0,
                };
                meter.spend(ELEMENT + on.pixels() * FILTERED.max(each * 2.0))?;
            }
            Ok(())
        })
    }
}

/// The most of `on` that something within `bounds` covers once `ts` moved it.
fn covered(bounds: Rect, ts: Transform, on: Area) -> Area {
    match bounds.transform(ts) {
        Some(bounds) => on.at_most(bounds.width() + 1.0, bounds.height() + 1.0),
        None => Area {
            width: 0.0,
            height: 0.0,
        },
    }
}

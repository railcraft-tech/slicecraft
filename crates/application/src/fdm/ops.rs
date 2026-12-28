//! `fdm_paint` ops as callers write them ([`PaintOp`]), and the rules for
//! which fields go together: [`specs`] checks them against a scene and gives
//! the [`OpSpec`]s that [`super::paint::paint`] runs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context as _, Result};
use serde::Deserialize;
use slicecraft_domain::fdm::Color;
use slicecraft_domain::resin::Preview;
use slicecraft_domain::scene::Scene;
use slicecraft_domain::view::{View, ViewFrame};

use super::paint::{
    Facing, FillSpec, Layer, OpKind, OpSpec, Select, ShellPick, ViewSelect, ViewShape, BLOCK,
    ENFORCE,
};

/// What support and seam paint does to the triangles it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Enforce,
    Block,
    /// Clears the paint.
    None,
}

/// How deep a view selection reaches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    /// Only what the view sees.
    #[default]
    Visible,
    Through,
}

/// One painting op, as `fdm_paint` `ops` takes it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaintOp {
    pub slot: Option<u32>,
    pub supports: Option<Mark>,
    pub seam: Option<Mark>,
    pub object: Option<String>,
    pub z: Option<Vec<f64>>,
    #[serde(rename = "box")]
    pub boxed: Option<Vec<f64>>,
    pub facing: Option<Facing>,
    pub sphere: Option<Vec<f64>>,
    pub ellipsoid: Option<Vec<f64>>,
    pub cylinder: Option<Vec<f64>>,
    pub view: Option<View>,
    pub polygon: Option<Vec<Vec<f64>>>,
    pub frame: Option<FrameArgs>,
    pub image: Option<PathBuf>,
    pub palette: Option<BTreeMap<String, u32>>,
    pub tolerance: Option<u32>,
    pub depth: Option<Depth>,
    pub depth_range: Option<Vec<f64>>,
    pub max_angle: Option<f64>,
    pub shell: Option<usize>,
    pub shell_at: Option<Vec<f64>>,
    pub fill: Option<FillArgs>,
    pub only: Option<Vec<u32>>,
    pub except: Option<Vec<u32>>,
    pub subdivide: Option<f64>,
    pub despeckle: Option<f64>,
    pub grow: Option<f64>,
    pub shrink: Option<f64>,
}

/// Pixel coordinates of a picture: where pixel (0, 0) is and how big a pixel is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameArgs {
    pub origin: Vec<f64>,
    pub mm_per_px: f64,
}

/// A bucket fill.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillArgs {
    pub seed: Vec<f64>,
    pub max_angle: Option<f64>,
    pub seed_angle: Option<f64>,
    pub stop_at_paint: Option<bool>,
}

/// What ops are checked against.
pub struct Context<'a> {
    pub scene: &'a Scene,
    /// The object for ops that name none; `None` is every object.
    pub object: Option<&'a str>,
    /// Slots the project can use.
    pub slots: u32,
    /// Reads the label picture an `image` op names.
    pub picture: &'a dyn Fn(&Path) -> Result<Preview>,
}

/// Check `ops` and give them as the painter takes them. An `image` op gives
/// one spec per palette colour.
pub fn specs(ops: &[PaintOp], context: &Context<'_>) -> Result<Vec<OpSpec>> {
    let mut out = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        out.extend(op_specs(op, context).with_context(|| format!("op {i}"))?);
    }
    Ok(out)
}

fn exact<const N: usize>(v: &[f64], what: &str) -> Result<[f64; N]> {
    v.try_into()
        .map_err(|_| anyhow!("{what} takes {N} numbers, not {}", v.len()))
}

fn optional<const N: usize>(v: &Option<Vec<f64>>, what: &str) -> Result<Option<[f64; N]>> {
    v.as_deref().map(|v| exact(v, what)).transpose()
}

fn check_slot(slot: u32, slots: u32, erase: bool) -> Result<()> {
    if (slot == 0 && !erase) || slot > slots {
        bail!("slot {slot} is outside {}..{slots}", u32::from(!erase));
    }
    Ok(())
}

impl PaintOp {
    /// The selection, without its view.
    fn select(&self) -> Result<Select> {
        Ok(Select {
            z: optional(&self.z, "z")?,
            boxed: optional(&self.boxed, "box")?,
            facing: self.facing.unwrap_or_default(),
            sphere: optional(&self.sphere, "sphere")?,
            ellipsoid: optional(&self.ellipsoid, "ellipsoid")?,
            cylinder: optional(&self.cylinder, "cylinder")?,
            view: None,
            shell: match (self.shell, &self.shell_at) {
                (Some(_), Some(_)) => bail!("give shell or shell_at, not both"),
                (Some(n), None) => Some(ShellPick::Index(n)),
                (None, Some(p)) => Some(ShellPick::At(exact(p, "shell_at")?)),
                (None, None) => None,
            },
            fill: self
                .fill
                .as_ref()
                .map(|f| -> Result<FillSpec> {
                    Ok(FillSpec {
                        seed: exact(&f.seed, "fill seed")?,
                        max_angle: f.max_angle.unwrap_or(30.0),
                        seed_angle: f.seed_angle.unwrap_or(75.0),
                        stop_at_paint: f.stop_at_paint.unwrap_or(true),
                    })
                })
                .transpose()?,
            only: self.only.clone().unwrap_or_default(),
            except: self.except.clone().unwrap_or_default(),
        })
    }

    fn wants_view(&self) -> bool {
        self.view.is_some()
            || self.polygon.is_some()
            || self.depth.is_some()
            || self.depth_range.is_some()
            || self.max_angle.is_some()
    }

    fn view_select(&self, shape: ViewShape) -> Result<ViewSelect> {
        Ok(ViewSelect {
            view: self
                .view
                .context("polygon, image, depth, depth_range, and max_angle need view")?,
            shape,
            visible: self.depth.unwrap_or_default() == Depth::Visible,
            depth_range: optional(&self.depth_range, "depth_range")?,
            max_angle: self.max_angle,
        })
    }

    /// The frame pixel coordinates are in, for a picture of this size.
    fn view_frame(&self, width: u32, height: u32) -> Result<Option<ViewFrame>> {
        let Some(f) = &self.frame else {
            return Ok(None);
        };
        let view = self.view.context("frame needs view")?;
        if f.mm_per_px.is_nan() || f.mm_per_px <= 0.0 {
            bail!("frame mm_per_px must be above 0");
        }
        Ok(Some(ViewFrame {
            view,
            origin: exact(&f.origin, "frame origin")?,
            mm_per_px: f.mm_per_px,
            width,
            height,
        }))
    }

    /// The polygon in view millimetres, or everything the view shows.
    fn outline(&self) -> Result<ViewShape> {
        let Some(points) = &self.polygon else {
            return Ok(ViewShape::Everything);
        };
        let frame = self.view_frame(0, 0)?;
        let points = points
            .iter()
            .map(|p| {
                let [x, y] = exact(p, "a polygon point")?;
                Ok(match &frame {
                    Some(f) => f.to_view(x, y),
                    None => [x, y],
                })
            })
            .collect::<Result<_>>()?;
        Ok(ViewShape::Polygon(points))
    }

    /// The selections of an `image` op with the slot each paints: one per
    /// palette colour, all from one label per pixel.
    fn labels(
        &self,
        image: &Path,
        select: &Select,
        context: &Context<'_>,
    ) -> Result<Vec<(u32, Select)>> {
        let palette = self
            .palette
            .as_ref()
            .context("an image op needs palette: colour to slot, for example {\"#ff0000\": 4}")?;
        let mut colors = Vec::new();
        for (text, slot) in palette {
            check_slot(*slot, context.slots, true)?;
            let c = Color::parse(text).map_err(anyhow::Error::msg)?;
            colors.push((c.0, *slot));
        }
        if colors.len() > 250 {
            bail!("palette has more than 250 colours");
        }
        let picture = (context.picture)(image)?;
        let frame = self.view_frame(picture.width, picture.height)?.context(
            "an image op needs frame (origin and mm_per_px, as mesh_render reports them)",
        )?;
        let tolerance = i32::try_from(self.tolerance.unwrap_or(24)).unwrap_or(255);
        let labels: Vec<u8> = picture
            .rgb
            .chunks_exact(3)
            .map(|px| {
                colors
                    .iter()
                    .enumerate()
                    .map(|(i, (c, _))| {
                        let d = (0..3)
                            .map(|k| (i32::from(px[k]) - i32::from(c[k])).abs())
                            .max()
                            .unwrap_or(0);
                        (d, i)
                    })
                    .filter(|(d, _)| *d <= tolerance)
                    .min()
                    .map_or(255, |(_, i)| i as u8)
            })
            .collect();
        let labels = Arc::new(labels);
        colors
            .iter()
            .enumerate()
            .map(|(i, (_, slot))| {
                let mut select = select.clone();
                select.view = Some(self.view_select(ViewShape::Labels {
                    frame,
                    labels: labels.clone(),
                    label: i as u8,
                })?);
                Ok((*slot, select))
            })
            .collect()
    }
}

fn op_specs(op: &PaintOp, context: &Context<'_>) -> Result<Vec<OpSpec>> {
    let slots = context.slots;
    let objects = match op.object.as_deref().or(context.object) {
        Some(key) => Some(vec![super::find_object(context.scene, key)?]),
        None => None,
    };
    let actions = [
        op.despeckle.is_some(),
        op.grow.is_some(),
        op.shrink.is_some(),
        op.image.is_some(),
    ];
    if actions.iter().filter(|b| **b).count() > 1 {
        bail!("give one of despeckle, grow, shrink, or image per op");
    }
    for s in op.only.iter().chain(&op.except).flatten() {
        check_slot(*s, slots, false)?;
    }
    let mut select = op.select()?;
    // Support or seam paint instead of a slot.
    let marked = match (op.supports, op.seam) {
        (Some(_), Some(_)) => bail!("give supports or seam, not both"),
        (Some(m), None) => Some((Layer::Supports, m)),
        (None, Some(m)) => Some((Layer::Seam, m)),
        (None, None) => None,
    };
    let layer = marked.map_or(Layer::Color, |(l, _)| l);
    let spec = |kind: OpKind| OpSpec {
        objects: objects.clone(),
        layer,
        kind,
        subdivide: op.subdivide,
    };
    if let Some((layer, mark)) = marked {
        if op.slot.is_some()
            || actions.contains(&true)
            || !select.only.is_empty()
            || !select.except.is_empty()
        {
            bail!(
                "{} paint takes a selection only: no slot, image, only, except, despeckle, grow, or shrink",
                layer.name()
            );
        }
        let state = match mark {
            Mark::Enforce => ENFORCE,
            Mark::Block => BLOCK,
            Mark::None => 0,
        };
        if op.wants_view() {
            select.view = Some(op.view_select(op.outline()?)?);
        }
        // `none` alone clears the whole layer.
        if select.is_empty() && state != 0 {
            bail!(
                "say where to paint {}: facing, z, box, a solid, view, shell, or fill",
                layer.name()
            );
        }
        return Ok(vec![spec(OpKind::Paint {
            slot: state,
            select,
        })]);
    }
    if let Some(area) = op.despeckle {
        if op.slot.is_some() || !select.is_empty() || op.wants_view() {
            bail!("despeckle takes only object");
        }
        if area.is_nan() || area <= 0.0 {
            bail!("despeckle is an area in mm² above 0");
        }
        return Ok(vec![spec(OpKind::Despeckle { area })]);
    }
    if let Some(image) = &op.image {
        if op.slot.is_some() || op.polygon.is_some() {
            bail!("an image op takes its slots from palette, and no polygon");
        }
        return Ok(op
            .labels(image, &select, context)?
            .into_iter()
            .map(|(slot, select)| spec(OpKind::Paint { slot, select }))
            .collect());
    }
    if op.wants_view() {
        select.view = Some(op.view_select(op.outline()?)?);
    } else if op.frame.is_some() {
        bail!("frame needs view and polygon or image");
    }
    if let Some(distance) = op.grow.or(op.shrink) {
        let slot = op.slot.context("grow and shrink need slot")?;
        check_slot(slot, slots, false)?;
        if distance.is_nan() || distance <= 0.0 {
            bail!("grow and shrink take a distance in mm above 0");
        }
        return Ok(vec![spec(if op.grow.is_some() {
            OpKind::Grow {
                slot,
                distance,
                select,
            }
        } else {
            OpKind::Shrink {
                slot,
                distance,
                select,
            }
        })]);
    }
    let slot = op
        .slot
        .context("give slot (0 erases), or despeckle, grow, shrink, or image")?;
    check_slot(slot, slots, true)?;
    if select.is_empty() {
        bail!("say what to paint: z, box, facing, sphere, ellipsoid, cylinder, view, shell, shell_at, fill, only, or except");
    }
    Ok(vec![spec(OpKind::Paint { slot, select })])
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::Object;

    use super::*;

    /// What `op` becomes on a plate of two objects and four slots, with a
    /// two-pixel label picture (red, blue).
    fn check(op: Value) -> Result<Vec<OpSpec>> {
        let scene = Scene {
            objects: ["Body", "Lid"]
                .map(|n| Object::from_mesh(n, Mesh::cuboid([0.0; 3], [1.0; 3])))
                .into(),
            ..Scene::default()
        };
        let op: PaintOp = serde_json::from_value(op)?;
        specs(
            &[op],
            &Context {
                scene: &scene,
                object: None,
                slots: 4,
                picture: &|_| {
                    Ok(Preview {
                        width: 2,
                        height: 1,
                        rgb: vec![250, 5, 5, 0, 0, 255],
                    })
                },
            },
        )
    }

    fn select_of(specs: &[OpSpec]) -> &Select {
        match &specs[0].kind {
            OpKind::Paint { select, .. } => select,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fields_that_do_not_go_together_are_refused() {
        for (op, why) in [
            (json!({"slot": 5, "z": [0, 1]}), "slot 5 is outside 0..4"),
            (json!({"slot": 1}), "say what to paint"),
            (json!({"z": [0, 1]}), "give slot"),
            (
                json!({"slot": 1, "z": [0, 1, 2]}),
                "z takes 2 numbers, not 3",
            ),
            (json!({"slot": 1, "object": "Base"}), "no object 'Base'"),
            (json!({"slot": 1, "only": [0]}), "slot 0 is outside 1..4"),
            (
                json!({"slot": 1, "shell": 0, "shell_at": [0, 0, 0]}),
                "shell or shell_at",
            ),
            (json!({"slot": 1, "polygon": [[0, 0]]}), "need view"),
            (json!({"slot": 1, "depth": "through"}), "need view"),
            (
                json!({"slot": 1, "z": [0, 1], "frame": {"origin": [0, 0], "mm_per_px": 1}}),
                "frame needs view",
            ),
            (
                json!({"slot": 1, "view": "top", "polygon": [[0, 0]], "frame": {"origin": [0, 0], "mm_per_px": 0}}),
                "mm_per_px must be above 0",
            ),
            (json!({"despeckle": 1, "grow": 1}), "one of despeckle"),
            (json!({"despeckle": 1, "slot": 2}), "takes only object"),
            (json!({"despeckle": 0}), "above 0"),
            (json!({"grow": 1}), "need slot"),
            (json!({"slot": 2, "shrink": -1}), "above 0"),
            (
                json!({"supports": "enforce"}),
                "say where to paint supports",
            ),
            (
                json!({"supports": "block", "seam": "block"}),
                "supports or seam",
            ),
            (
                json!({"seam": "enforce", "slot": 1, "facing": "up"}),
                "takes a selection only",
            ),
            (json!({"image": "a.png"}), "needs palette"),
            (
                json!({"image": "a.png", "palette": {"red": 1}, "view": "front"}),
                "needs frame",
            ),
            (
                json!({"image": "a.png", "palette": {"red": 9}, "view": "front"}),
                "slot 9 is outside",
            ),
            (json!({"slot": 1, "facing": "north"}), "unknown variant"),
        ] {
            let err = format!("{:#}", check(op.clone()).unwrap_err());
            assert!(err.contains(why), "{op}: {err}");
        }
    }

    #[test]
    fn defaults_fill_in_what_an_op_leaves_out() {
        let fill = check(json!({"slot": 0, "fill": {"seed": [1, 2, 3]}})).unwrap();
        let f = select_of(&fill).fill.as_ref().unwrap();
        assert_eq!((f.max_angle, f.seed_angle), (30.0, 75.0));
        assert!(f.stop_at_paint);
        let view = check(json!({"slot": 1, "object": "Lid", "view": "left"})).unwrap();
        assert_eq!(view[0].objects, Some(vec![1]));
        let v = select_of(&view).view.as_ref().unwrap();
        assert!(v.visible && matches!(v.shape, ViewShape::Everything));
        let through = check(json!({"slot": 1, "view": "left", "depth": "through"})).unwrap();
        assert!(!select_of(&through).view.as_ref().unwrap().visible);
        // Clearing support paint needs no selection.
        let clear = check(json!({"supports": "none"})).unwrap();
        assert_eq!(clear[0].layer, Layer::Supports);
        assert!(select_of(&clear).is_empty());
    }

    #[test]
    fn polygon_pixels_and_picture_colours_use_the_frame() {
        let frame = json!({"origin": [10, 50], "mm_per_px": 0.5});
        let polygon = check(
            json!({"slot": 1, "view": "front", "polygon": [[0, 0], [4, 0], [4, 8]], "frame": frame}),
        )
        .unwrap();
        let ViewShape::Polygon(points) = &select_of(&polygon).view.as_ref().unwrap().shape else {
            panic!("a polygon");
        };
        assert_eq!(points[0], [10.0, 50.0]);
        assert_eq!(points[2], [12.0, 46.0]);
        let image = check(
            json!({"image": "a.png", "view": "front", "frame": frame, "palette": {"#ff0000": 3, "#0000ff": 0}}),
        )
        .unwrap();
        // The palette is sorted by colour: blue erases, red paints slot 3.
        assert_eq!(image.len(), 2);
        let ViewShape::Labels { labels, .. } = &select_of(&image).view.as_ref().unwrap().shape
        else {
            panic!("labels");
        };
        assert_eq!(**labels, vec![1, 0]);
        assert!(matches!(image[1].kind, OpKind::Paint { slot: 3, .. }));
    }
}

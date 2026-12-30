use crate::{
    App,
    render::render_frames::validate_camera,
    scene::{Scene, Transform, Vertex, cross, dot, sub},
    storage::{json_bytes, text},
    texture,
    uv::{self, NAMES, VERTS},
};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod output;
pub(crate) use output::encode as encode_frame;
mod pick;
mod raster;

type Point = [f64; 2];
type Tint = [u8; 3];

enum Surface {
    Atlas {
        face: usize,
        uv: [Point; 4],
        bounds: [u32; 4],
    },
    Clay([u8; 4]),
}
struct Material {
    cube: usize,
    side: usize,
    surface: Surface,
    opaque: bool,
    blend: bool,
}
impl Material {
    fn is_clay(&self) -> bool {
        matches!(self.surface, Surface::Clay(_))
    }
}
struct Stage {
    scene: Scene,
    base: Option<RgbaImage>,
    emission: Option<RgbaImage>,
    panels: Vec<Material>,
    active: Vec<usize>,
}
struct Camera {
    size: u32,
    samples: u32,
    center: Vertex,
    span: f64,
    distance: Option<f64>,
    yaw: f64,
    pitch: f64,
    ambient: f64,
    gain: f64,
    background: Tint,
}
struct Lens {
    sy: f64,
    cy: f64,
    sp: f64,
    cp: f64,
    scale: f64,
    mid: f64,
}
struct Face {
    panel: usize,
    z: Vertex,
    edge: [Vertex; 3],
    det: f64,
    bounds: [[u32; 2]; 2],
    shade: f64,
}
struct Fragment {
    depth: f64,
    s: f64,
    t: f64,
    texel: Option<[u32; 2]>,
    base: [u8; 4],
    glow: [u8; 4],
}

impl Fragment {
    fn light(&self, gain: f64) -> Tint {
        let brightness = gain * f64::from(self.glow[3]) / 255.;
        std::array::from_fn(|i| (brightness * f64::from(self.glow[i]) + 0.5) as u8)
    }
}
fn classify(
    base: &RgbaImage,
    glow: Option<&RgbaImage>,
    bounds: [u32; 4],
    budget: &mut usize,
) -> Result<(bool, bool)> {
    let [x0, y0, x1, y1] = bounds;
    *budget = budget
        .checked_sub(((x1 - x0) * (y1 - y0)) as usize)
        .context("Too many distinct atlas regions")?;
    let mut opaque = false;
    let mut blend = false;
    for y in y0..y1 {
        for x in x0..x1 {
            let alpha = base.get_pixel(x, y)[3];
            if alpha == 255 {
                opaque = true;
            } else if alpha != 0
                || glow.is_some_and(|img| {
                    let p = img.get_pixel(x, y).0;
                    p[3] != 0 && p[..3] != [0; 3]
                })
            {
                blend = true;
            }
            if opaque && blend {
                return Ok((true, true));
            }
        }
    }
    Ok((opaque, blend))
}
impl Stage {
    fn load(app: &App, args: &Value) -> Result<Self> {
        let clay = args["clay"]
            .as_str()
            .map(|value| -> Result<_> {
                ensure!(value.len() == 6, "Use an opaque RRGGBB clay colour");
                Ok(texture::color(value)?.0)
            })
            .transpose()?;
        let mut scene = app.local_scene(args)?;
        let read = |path: &str| texture::decode(&app.read(path, &["png"])?);
        let base = if let Some(source) = args["texture"].as_str() {
            Some(read(source)?)
        } else {
            scene
                .embedded
                .take()
                .as_deref()
                .map(texture::from_b64)
                .transpose()?
        };
        ensure!(
            base.is_some() || clay.is_some(),
            "Supply a texture PNG or a single embedded PNG"
        );
        let emission = args["emission"].as_str().map(read).transpose()?;
        if let Some(light) = emission.as_ref() {
            let bitmap = base.as_ref().context("Emission requires a base texture")?;
            ensure!(
                light.dimensions() == bitmap.dimensions(),
                "Emission and texture sizes differ"
            );
        }
        let atlas = if let Some(bitmap) = base.as_ref()
            && (clay.is_none() || scene.cubes.iter().any(|c| !c.panels.is_empty()))
        {
            let sheet = scene.resolution()?;
            let dims = [bitmap.width(), bitmap.height()];
            let scale = [0, 1].map(|i| f64::from(dims[i]) / sheet[i]);
            Some((bitmap, dims, scale))
        } else {
            None
        };
        let mut selected = BTreeSet::new();
        if let Some(names) = args["bones"].as_array() {
            ensure!((1..=256).contains(&names.len()), "Use 1..256 bone names");
            for value in names {
                let name = value.as_str().context("Expected bone name")?;
                let id = *scene.ids.get(name).context("Unknown bone")?;
                ensure!(selected.insert(id), "Duplicate bone name");
            }
        }
        let mut panels = vec![];
        let mut active = vec![];
        let mut seen = BTreeMap::new();
        let mut budget = 128_000_000;
        for (cube, c) in scene.cubes.iter().enumerate() {
            if !selected.is_empty() && !selected.contains(&c.owner) {
                continue;
            }
            let mut plain = c.faces;
            for (face, f) in c.panels.iter().enumerate() {
                plain[f.side] = false;
                let (base, dims, scale) =
                    atlas.context("Mapped faces require a texture PNG or a single embedded PNG")?;
                let uv = uv::pixels(f, scale);
                let mut bounds = [0; 4];
                for i in 0..2 {
                    let lo = uv.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
                    let hi = uv.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
                    ensure!(
                        lo >= -1e-6 && hi <= f64::from(dims[i]) + 1e-6,
                        "UV outside atlas at {}",
                        f.location
                    );
                    bounds[i] = (lo.floor() as u32).min(dims[i] - 1);
                    bounds[2 + i] = (hi.ceil() as u32).clamp(bounds[i] + 1, dims[i]);
                }
                let (opaque, blend) = match seen.entry(bounds) {
                    std::collections::btree_map::Entry::Occupied(e) => *e.get(),
                    std::collections::btree_map::Entry::Vacant(e) => {
                        *e.insert(classify(base, emission.as_ref(), bounds, &mut budget)?)
                    }
                };
                if opaque || blend {
                    panels.push(Material {
                        cube,
                        side: f.side,
                        surface: Surface::Atlas { face, uv, bounds },
                        opaque,
                        blend,
                    });
                }
            }
            if let Some(color) = clay {
                for (side, draw) in plain.into_iter().enumerate() {
                    if draw {
                        panels.push(Material {
                            cube,
                            side,
                            surface: Surface::Clay(color),
                            opaque: true,
                            blend: false,
                        });
                    }
                }
            }
            if !c.panels.is_empty() || (clay.is_some() && plain.contains(&true)) {
                active.push(cube);
            }
        }
        if active.is_empty() && clay.is_some() {
            active.extend(
                scene
                    .cubes
                    .iter()
                    .enumerate()
                    .filter(|(_, cube)| selected.is_empty() || selected.contains(&cube.owner))
                    .map(|(i, _)| i),
            );
        }
        ensure!(!active.is_empty(), "No textured faces in selection");
        Ok(Self {
            scene,
            base,
            emission,
            panels,
            active,
        })
    }
    fn fit(&self, time: f64, args: &Value) -> Result<(Vertex, f64)> {
        if let (Some(center), Some(span)) = (args.get("center"), args["span"].as_f64()) {
            return Ok((uv::vector(center)?, span));
        }
        let world = self.scene.world(time)?;
        let vertices = || self.active.iter().flat_map(|i| world[*i]);
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for p in vertices() {
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        let center = args
            .get("center")
            .map(uv::vector)
            .transpose()?
            .unwrap_or_else(|| std::array::from_fn(|i| (low[i] + high[i]) * 0.5));
        if let Some(span) = args["span"].as_f64() {
            return Ok((center, span));
        }
        let mut radius = vertices()
            .map(|p| {
                let d = sub(p, center);
                dot(d, d)
            })
            .fold(0., f64::max)
            .sqrt()
            .max(0.001);
        if let Some(d) = args["distance"].as_f64() {
            ensure!(
                d > radius,
                "Set center and span explicitly for a close perspective view"
            );
            radius /= (1. - (radius / d).powi(2)).sqrt();
        }
        Ok((center, 2.14 * radius))
    }
}
impl Camera {
    fn read(args: &Value, fit: (Vertex, f64)) -> Result<Self> {
        validate_camera(args)?;
        let size = args["size"].as_u64().unwrap_or(512);
        let samples = args["samples"].as_u64().unwrap_or(1);
        ensure!(
            (64..=1536).contains(&size) && (1..=4).contains(&samples) && size * samples <= 4608,
            "Expected size 64..1536 and samples 1..4, size * samples <= 4608"
        );
        let center = args
            .get("center")
            .map(uv::vector)
            .transpose()?
            .unwrap_or(fit.0);
        ensure!(
            center.iter().all(|n| n.abs() <= 65536.),
            "Invalid fitted center"
        );
        let span = args["span"].as_f64().unwrap_or(fit.1);
        ensure!((0.001..=131072.).contains(&span), "Invalid fitted span");
        let [r, g, b, a] = texture::color(args["background"].as_str().unwrap_or("100e1b"))?.0;
        ensure!(a == 255, "Use an opaque background");
        Ok(Self {
            size: size as u32,
            samples: samples as u32,
            center,
            span,
            distance: args["distance"].as_f64(),
            pitch: args["pitch"].as_f64().unwrap_or(0.),
            yaw: args["yaw"].as_f64().unwrap_or(0.),
            ambient: args["ambient"].as_f64().unwrap_or(1.),
            gain: args["gain"].as_f64().unwrap_or(1.),
            background: [r, g, b],
        })
    }
    fn settings(&self) -> Value {
        let mut settings = json!({"size":self.size,"samples":self.samples,"center":self.center,"span":self.span,"yaw":self.yaw,"pitch":self.pitch,"ambient":self.ambient,"gain":self.gain,"background":format!("{:02x}{:02x}{:02x}",self.background[0],self.background[1],self.background[2])});
        if let Some(d) = self.distance {
            settings["distance"] = json!(d);
        }
        settings
    }
}
impl Lens {
    fn new(camera: &Camera) -> Self {
        let dim = f64::from(camera.size * camera.samples);
        let (sy, cy) = camera.yaw.rem_euclid(360.).to_radians().sin_cos();
        let (sp, cp) = camera.pitch.to_radians().sin_cos();
        Self {
            sy,
            cy,
            sp,
            cp,
            scale: dim / camera.span,
            mid: dim * 0.5,
        }
    }
    fn project(&self, point: Vertex, camera: &Camera) -> (Vertex, f64) {
        let [x, y, z] = sub(point, camera.center);
        let ahead = self.sy * x + self.cy * z;
        let depth = self.cp * ahead + self.sp * y;
        let w = 1. - camera.distance.map_or(0., |dist| depth / dist);
        let mid = self.mid * w;
        (
            [
                (self.cy * x - self.sy * z) * self.scale + mid,
                (self.sp * ahead - self.cp * y) * self.scale + mid,
                w,
            ],
            depth,
        )
    }
}

impl Face {
    fn project(
        panel: usize,
        indices: [usize; 4],
        world: &[Vertex; 8],
        screen: &[(Vertex, f64); 8],
        camera: &Camera,
        shade: bool,
        mirrored: bool,
    ) -> Option<Self> {
        let [(h0, z0), (h1, z1), (h2, _), (h3, z3)] = indices.map(|i| screen[i]);
        let a = sub(h3, h0);
        let b = sub(h1, h0);
        let mut d = cross(a, b);
        let mut u = cross(b, h0);
        let mut v = cross(h0, a);
        if mirrored {
            d = d.map(|n| -n);
            u = u.map(|n| -n);
            v = v.map(|n| -n);
        }
        let det = dot(h0, d);
        if det <= 1e-10 {
            return None;
        }
        let dim = camera.size * camera.samples;
        let mut low = [f64::from(dim); 2];
        let mut high = [0_f64; 2];
        let vertices = [h0, h1, h2, h3];
        let mut include = |p: Vertex| {
            for j in 0..2 {
                let pos = p[j] / p[2];
                low[j] = low[j].min(pos);
                high[j] = high[j].max(pos);
            }
        };
        for i in 0..4 {
            let p = vertices[i];
            let q = vertices[(i + 1) % 4];
            if p[2] >= NEAR {
                include(p);
            }
            if (p[2] < NEAR) != (q[2] < NEAR) {
                let t = (NEAR - p[2]) / (q[2] - p[2]);
                include([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, NEAR]);
            }
        }
        let bounds = [0, 1].map(|i| [low[i].floor() as u32, (high[i].ceil() as u32).min(dim)]);
        if bounds.iter().any(|b| b[0] >= b[1]) {
            return None;
        }
        let level = if shade {
            let [v0, v1, _, v3] = indices.map(|i| world[i]);
            let n = cross(sub(v1, v0), sub(v3, v0));
            let norm = dot(n, n);
            if norm == 0. {
                return None;
            }
            let top = if (n[1] > 0.) != mirrored { 0.34 } else { -0.13 };
            0.66 + (0.17 * n[2] * n[2] + top * n[1] * n[1]) / norm
        } else {
            1.
        };
        Some(Self {
            panel,
            z: [z0, z3 - z0, z1 - z0],
            edge: [d, u, v],
            det,
            bounds,
            shade: level * camera.ambient,
        })
    }
    fn sample(&self, stage: &Stage, x: f64, y: f64, front: f64) -> Option<Fragment> {
        let p = [x, y, 1.];
        let [den, u, v] = self.edge.map(|row| dot(row, p));
        let eps = den * 1e-10;
        if den <= 0.
            || u < -eps
            || v < -eps
            || u > den + eps
            || v > den + eps
            || self.det < NEAR * den
        {
            return None;
        }
        let s = u / den;
        let t = v / den;
        let depth = dot(self.z, [1., s, t]);
        if depth <= front {
            return None;
        }
        let (uv, bounds) = match &stage.panels[self.panel].surface {
            Surface::Clay(color) => {
                return Some(Fragment {
                    depth,
                    s,
                    t,
                    base: *color,
                    glow: [0; 4],
                    texel: None,
                });
            }
            Surface::Atlas { uv, bounds, .. } => (uv, bounds),
        };
        let [x, y] = [0, 1].map(|i| {
            let value = uv[0][i]
                + s.clamp(1e-7, 1. - 1e-7) * (uv[3][i] - uv[0][i])
                + t.clamp(1e-7, 1. - 1e-7) * (uv[1][i] - uv[0][i]);
            ((value + 1e-8) as u32).clamp(bounds[i], bounds[i + 2] - 1)
        });
        let base = stage.base.as_ref()?.get_pixel(x, y).0;
        let glow = stage
            .emission
            .as_ref()
            .map(|m| m.get_pixel(x, y).0)
            .unwrap_or([0; 4]);
        if base[3] == 0 && (glow[3] == 0 || glow[..3] == [0; 3]) {
            return None;
        }
        Some(Fragment {
            depth,
            s,
            t,
            base,
            glow,
            texel: Some([x, y]),
        })
    }
}
const NEAR: f64 = 1e-5;
impl Stage {
    fn faces(&self, camera: &Camera, world: &[[Vertex; 8]], poses: &[Transform]) -> Vec<Face> {
        let lens = Lens::new(camera);
        let mut result = Vec::with_capacity(self.panels.len() / 2);
        let mut last = None;
        let mut screen = [([0.; 3], 0.); 8];
        let mut mirrored = false;
        for (index, mat) in self.panels.iter().enumerate() {
            let cube = &self.scene.cubes[mat.cube];
            let points = &world[mat.cube];
            if last != Some(mat.cube) {
                screen = points.map(|v| lens.project(v, camera));
                mirrored = poses[cube.owner].mirrored();
                last = Some(mat.cube);
            }
            let corners = VERTS[mat.side].map(usize::from);
            if let Some(face) = Face::project(
                index, corners, points, &screen, camera, cube.shade, mirrored,
            ) {
                result.push(face);
            }
        }
        result
    }
}

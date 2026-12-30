use super::{VERTS, parse, pixels, sample, vector};
use crate::{App, storage::text, texture};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde_json::{Value, json};

type Vertex = [f64; 3];

struct Canvas {
    image: RgbaImage,
    depth: Vec<f64>,
    budget: usize,
}

pub(crate) fn cube_vertices(cube: &Value) -> Result<[Vertex; 8]> {
    let [x, y, z] = vector(&cube["origin"])?;
    let size = vector::<3>(&cube["size"])?;
    let origin = [-x - size[0], y, z];
    let padding = cube
        .get("inflate")
        .map(|v| v.as_f64().context("Expected numeric inflate"))
        .transpose()?
        .unwrap_or(0.);
    ensure!(
        padding.abs() < 1e6 && size.iter().all(|n| *n >= 0. && n + padding * 2. >= 0.),
        "Invalid cube dimensions or inflate"
    );
    let [px, py, pz] = cube
        .get("pivot")
        .map(vector)
        .transpose()?
        .unwrap_or([0.; 3]);
    let pivot = [-px, py, pz];
    let [rx, ry, rz] = cube
        .get("rotation")
        .map(vector)
        .transpose()?
        .unwrap_or([0.; 3]);
    let rotations = [-rx, -ry, rz].map(|angle| angle.to_radians().sin_cos());
    Ok(std::array::from_fn(|corner| {
        let mut point: Vertex = std::array::from_fn(|axis| {
            let upper = corner & (4 >> axis) != 0;
            origin[axis] - pivot[axis]
                + if upper {
                    size[axis] + padding
                } else {
                    -padding
                }
        });
        for (axis, (sin, cos)) in rotations.iter().enumerate() {
            let a = (axis + 1) % 3;
            let b = (axis + 2) % 3;
            (point[a], point[b]) = (
                point[a] * cos - point[b] * sin,
                point[a] * sin + point[b] * cos,
            );
        }
        std::array::from_fn(|i| point[i] + pivot[i])
    }))
}

impl Canvas {
    fn draw_panel(
        &mut self,
        corners: [Vertex; 4],
        uv: [[f64; 2]; 4],
        atlas: &RgbaImage,
        shade: f64,
    ) -> Result<()> {
        let [x, y, z] = corners[0];
        let [sx, sy, sz]: Vertex = std::array::from_fn(|i| corners[3][i] - corners[0][i]);
        let [tx, ty, tz]: Vertex = std::array::from_fn(|i| corners[1][i] - corners[0][i]);
        let det = sx * ty - sy * tx;
        if det <= 1e-10 {
            return Ok(());
        }
        let size = self.image.width();
        let bounds = |i: usize| {
            let lo = corners.iter().map(|p| p[i]).fold(size as f64, f64::min);
            let hi = corners.iter().map(|p| p[i]).fold(0., f64::max);
            (lo.floor() as u32)..(hi.ceil() as u32).min(size)
        };
        let xs = bounds(0);
        let ys = bounds(1);
        self.budget = self
            .budget
            .checked_sub(xs.len() * ys.len())
            .context("Too many overlapping faces for this preview size")?;
        for row in ys {
            let dy = f64::from(row) + 0.5 - y;
            for col in xs.clone() {
                let dx = f64::from(col) + 0.5 - x;
                let s = (dx * ty - dy * tx) / det;
                let t = (dy * sx - dx * sy) / det;
                if !(-1e-10..=1.0000000001).contains(&s) || !(-1e-10..=1.0000000001).contains(&t) {
                    continue;
                }
                let index = (row * size + col) as usize;
                let depth = z + s * sz + t * tz;
                if depth <= self.depth[index] {
                    continue;
                }
                let mut color = sample(
                    atlas,
                    &uv,
                    s.clamp(1e-6, 1. - 1e-6),
                    t.clamp(1e-6, 1. - 1e-6),
                );
                if color[3] < 128 {
                    continue;
                }
                for channel in &mut color.0[..3] {
                    *channel = (f64::from(*channel) * shade).round() as u8;
                }
                color[3] = 255;
                self.depth[index] = depth;
                self.image.put_pixel(col, row, color);
            }
        }
        Ok(())
    }
}

impl App {
    pub(crate) fn uv_preview(&self, args: &Value) -> Result<Value> {
        let size = args["size"].as_u64().unwrap_or(512);
        ensure!((64..=1536).contains(&size), "Expected size 64..1536");
        let size = size as u32;
        let background = texture::color(args["background"].as_str().unwrap_or("100e1b"))?;
        let yaw = args["yaw"].as_f64().unwrap_or(0.);
        let pitch = args["pitch"].as_f64().unwrap_or(0.);
        ensure!(
            yaw.is_finite() && (-90.0..=90.0).contains(&pitch),
            "Invalid camera yaw or pitch"
        );
        let (sy, cy) = (yaw % 360.).to_radians().sin_cos();
        let (sp, cp) = pitch.to_radians().sin_cos();
        let name = text(args, "bone")?;
        let mut model = self.read_json(text(args, "source")?)?;
        ensure!(
            model["minecraft:geometry"]
                .as_array()
                .is_some_and(|v| v.len() == 1),
            "Supply exactly one GeckoLib geometry"
        );
        let bones = model["minecraft:geometry"][0]
            .get_mut("bones")
            .and_then(Value::as_array_mut)
            .context("Expected bones array")?;
        bones.retain(|b| b["name"] == name);
        ensure!(!bones.is_empty(), "Missing bone {name}");
        ensure!(bones.len() == 1, "Duplicate bone {name}");
        let parsed = parse(&mut model)?;
        let cubes = model["minecraft:geometry"][0]["bones"][0]["cubes"]
            .as_array()
            .context("Expected cubes")?;
        let atlas = texture::decode(&self.read(text(args, "texture")?, &["png"])?)?;
        let scale = [
            f64::from(atlas.width()) / parsed.sheet[0],
            f64::from(atlas.height()) / parsed.sheet[1],
        ];
        let vertices = cubes
            .iter()
            .map(cube_vertices)
            .collect::<Result<Vec<_>>>()?;
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in vertices.iter().flatten() {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let center = args
            .get("center")
            .map(vector::<3>)
            .transpose()?
            .unwrap_or_else(|| std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5));
        let project = |p: Vertex| {
            let [x, y, z]: Vertex = std::array::from_fn(|i| p[i] - center[i]);
            let ahead = sy * x + cy * z;
            [cy * x - sy * z, sp * ahead - cp * y, cp * ahead + sp * y]
        };
        let span = args["span"].as_f64().unwrap_or_else(|| {
            let extent = vertices
                .iter()
                .flatten()
                .map(|p| project(*p))
                .map(|[x, y, _]| x.abs().max(y.abs()))
                .fold(0., f64::max);
            2.16 * extent
        });
        ensure!(
            (0.001..=131072.).contains(&span),
            "Expected span 0.001..131072"
        );
        let mut canvas = Canvas {
            image: RgbaImage::from_pixel(size, size, background),
            depth: vec![f64::NEG_INFINITY; (size * size) as usize],
            budget: 96_000_000,
        };
        let screen = |p: Vertex| {
            let [x, y, z] = project(p);
            [
                f64::from(size) * (0.5 + x / span),
                f64::from(size) * (0.5 + y / span),
                z,
            ]
        };
        for (points, faces) in vertices.iter().zip(&parsed.cubes) {
            let projected = points.map(screen);
            for f in faces {
                let uv = pixels(f, scale);
                ensure!(
                    uv.iter().all(|[u, v]| *u >= -1e-7
                        && *u <= f64::from(atlas.width()) + 1e-7
                        && *v >= -1e-7
                        && *v <= f64::from(atlas.height()) + 1e-7),
                    "UV out of bounds at {}",
                    f.location
                );
                let shade = [0.68, 0.68, 0.55, 1., 0.84, 0.84][f.side];
                canvas.draw_panel(
                    VERTS[f.side].map(|i| projected[i as usize]),
                    uv,
                    &atlas,
                    shade,
                )?;
            }
        }
        let mut result = json!({"size":size,"bone":name,"cubes":cubes.len(),"center":center,"span":span,"yaw":yaw,"pitch":pitch});
        if let Some(path) = args["out"].as_str() {
            self.write(path, &["png"], &texture::encode(&canvas.image)?)?;
            result["file"] = json!(path);
        }
        if args["preview"] != false {
            result["png_base64"] = json!(texture::to_b64(&canvas.image)?);
        }
        Ok(result)
    }
}

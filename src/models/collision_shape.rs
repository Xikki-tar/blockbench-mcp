use crate::{
    App,
    mesh::mesh_check::closed_solid,
    mesh::{Mesh, MotionScene},
    models::collision_check::selected_cubes,
    scene::{Vertex, cross, dot, sub},
    uv::vector,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{array, ops::Range};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capsule {
    from: Vertex,
    to: Option<Vertex>,
    radius: f64,
    #[serde(default)]
    inner: f64,
}

struct Grid {
    origin: Vertex,
    size: [usize; 3],
    density: usize,
    bits: Vec<u8>,
    budget: usize,
}

impl Grid {
    fn new(args: &Value) -> Result<Self> {
        let origin = args
            .get("origin")
            .map(vector)
            .transpose()?
            .unwrap_or([0.; 3]);
        let density = args["density"].as_u64().unwrap_or(2);
        ensure!((1..=4).contains(&density), "Use density 1..4");
        let density = density as usize;
        let units: [usize; 3] = args
            .get("size")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?
            .unwrap_or([16; 3]);
        ensure!(
            units.iter().all(|v| (1..=64).contains(v)),
            "Use size 1..64 on each axis"
        );
        let size = units.map(|n| n * density);
        let count = size.iter().product::<usize>();
        ensure!(
            count <= 2_097_152,
            "Reduce size or density to at most 2097152 cells"
        );
        Ok(Self {
            origin,
            size,
            density,
            bits: vec![0; count.div_ceil(8)],
            budget: 64_000_000,
        })
    }

    fn cell(&self, axis: usize, index: usize) -> f64 {
        self.origin[axis] + (index as f64 + 0.5) / self.density as f64
    }

    fn span(&self, axis: usize, low: f64, high: f64) -> Range<usize> {
        let limit = |v: f64| {
            ((v - self.origin[axis]) * self.density as f64).clamp(0., self.size[axis] as f64)
        };
        limit(low).floor() as usize..limit(high).ceil() as usize
    }

    fn spend(&mut self, samples: usize) -> Result<()> {
        self.budget = self
            .budget
            .checked_sub(samples)
            .context("Collision sampling budget exceeded")?;
        Ok(())
    }

    fn fill(&mut self, x: usize, y: usize, z: usize) {
        let index = (z * self.size[1] + y) * self.size[0] + x;
        self.bits[index / 8] |= 1 << (index % 8);
    }

    fn sample(&mut self, low: Vertex, high: Vertex, inside: impl Fn(Vertex) -> bool) -> Result<()> {
        let ranges: [_; 3] = array::from_fn(|i| self.span(i, low[i], high[i]));
        self.spend(ranges.iter().map(Range::len).product())?;
        let [xs, ys, zs] = ranges;
        for z in zs {
            for y in ys.clone() {
                for x in xs.clone() {
                    if inside([self.cell(0, x), self.cell(1, y), self.cell(2, z)]) {
                        self.fill(x, y, z);
                    }
                }
            }
        }
        Ok(())
    }

    fn cube(&mut self, mut v: [Vertex; 8], thickness: f64) -> Result<()> {
        let mut edges = [4, 2, 1].map(|i| sub(v[i], v[0]));
        if thickness > 0.
            && let Some(axis) = edges.iter().position(|&e| dot(e, e) < 1e-20)
        {
            let normal = cross(edges[(axis + 1) % 3], edges[(axis + 2) % 3]);
            let length = dot(normal, normal).sqrt();
            if length < 1e-12 {
                return Ok(());
            }
            edges[axis] = normal.map(|x| x * thickness / length);
            for (i, p) in v.iter_mut().enumerate() {
                let side = if i & (4 >> axis) == 0 { -0.5 } else { 0.5 };
                *p = array::from_fn(|j| p[j] + side * edges[axis][j]);
            }
        }
        let [a, b, c] = edges;
        let det = dot(a, cross(b, c));
        if det.abs() < 1e-12 {
            return Ok(());
        }
        let inverse = [cross(b, c), cross(c, a), cross(a, b)].map(|n| n.map(|x| x / det));
        let low = array::from_fn(|i| v.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min));
        let high = array::from_fn(|i| v.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max));
        self.sample(low, high, |p| {
            let local = sub(p, v[0]);
            inverse
                .iter()
                .all(|&n| (-1e-9..=1.000000001).contains(&dot(n, local)))
        })
    }

    fn capsule(&mut self, shape: Capsule) -> Result<()> {
        let Capsule {
            from,
            to,
            radius,
            inner,
        } = shape;
        let to = to.unwrap_or(from);
        ensure!(
            from.iter().chain(&to).all(|v| v.abs() < 1e6),
            "Invalid capsule endpoints"
        );
        ensure!(
            radius <= 128. && (0.0..radius).contains(&inner),
            "Expected 0 <= inner < radius <= 128"
        );
        let axis = sub(to, from);
        let length = dot(axis, axis);
        let low = array::from_fn(|i| from[i].min(to[i]) - radius);
        let high = array::from_fn(|i| from[i].max(to[i]) + radius);
        self.sample(low, high, |p| {
            let q = sub(p, from);
            let t = if length > 0. {
                (dot(q, axis) / length).clamp(0., 1.)
            } else {
                0.
            };
            let d = sub(q, axis.map(|v| v * t));
            (inner * inner..=radius * radius).contains(&dot(d, d))
        })
    }

    fn mesh(&mut self, mesh: &Mesh) -> Result<()> {
        ensure!(
            closed_solid(mesh),
            "Expected a closed consistently wound mesh: {}",
            mesh.name
        );
        let [width, height, depth] = self.size;
        self.spend(width * depth)?;
        let mut columns = vec![Vec::new(); width * depth];
        let mut hits = 0;
        for face in &mesh.faces {
            let ids = &face.indices;
            for pair in ids[1..].windows(2) {
                let [a, b, c] = [ids[0], pair[0], pair[1]].map(|i| mesh.vertices[i]);
                let normal = cross(sub(b, a), sub(c, a));
                if normal[1].abs() < 1e-12 {
                    continue;
                }
                let [xs, zs] = [0, 2]
                    .map(|i| self.span(i, a[i].min(b[i]).min(c[i]), a[i].max(b[i]).max(c[i])));
                self.spend(xs.len() * zs.len())?;
                let (b, c) = if normal[1] > 0. { (c, b) } else { (b, c) };
                for z in zs {
                    let pz = self.cell(2, z);
                    for x in xs.clone() {
                        let px = self.cell(0, x);
                        let inside = |u: Vertex, v: Vertex| {
                            let dx = v[0] - u[0];
                            let dz = v[2] - u[2];
                            let side = dx * (pz - u[2]) - dz * (px - u[0]);
                            if side.abs() < 1e-10 {
                                dz > 0. || (dz == 0. && dx < 0.)
                            } else {
                                side > 0.
                            }
                        };
                        if inside(a, b) && inside(b, c) && inside(c, a) {
                            hits += 1;
                            ensure!(hits <= 2_097_152, "Too many mesh intersections");
                            let y = a[1]
                                - ((px - a[0]) * normal[0] + (pz - a[2]) * normal[2]) / normal[1];
                            columns[z * width + x].push(y);
                        }
                    }
                }
            }
        }
        let base = self.origin[1];
        let scale = self.density as f64;
        let cut = |v: f64| (((v - base) * scale - 0.5).ceil() as usize).min(height);
        for (i, mut column) in columns.into_iter().enumerate() {
            ensure!(
                column.len() % 2 == 0,
                "Unpaired intersections in mesh {}",
                mesh.name
            );
            column.sort_unstable_by(f64::total_cmp);
            for span in column.chunks_exact(2) {
                let cells = cut(span[0])..cut(span[1]);
                self.spend(cells.len())?;
                for y in cells {
                    self.fill(i % width, y, i / width);
                }
            }
        }
        Ok(())
    }
}

impl App {
    pub(crate) fn collision_shape(&self, args: &Value) -> Result<Value> {
        let mut grid = Grid::new(args)?;
        let time = args["time"].as_f64().unwrap_or(0.);
        ensure!((0.0..=1000.).contains(&time), "Invalid time");
        if args.get("source").is_some() {
            if args["mesh"] == true {
                ensure!(
                    args.get("bones").is_none()
                        && args.get("animations").is_none()
                        && args.get("sheet_thickness").is_none(),
                    "Mesh mode uses the whole project and embedded clips"
                );
                let scene = MotionScene::read(self, args)?;
                for mesh in &scene.pose(time)?.meshes {
                    grid.mesh(mesh)?;
                }
            } else {
                let thickness = args["sheet_thickness"].as_f64().unwrap_or(0.);
                ensure!(
                    (0.0..=16.).contains(&thickness),
                    "Use sheet_thickness 0..16"
                );
                let scene = self.local_scene(args)?;
                let world = scene.world(time)?;
                for i in selected_cubes(args, &scene.cubes)? {
                    grid.cube(world[i], thickness)?;
                }
            }
        } else {
            ensure!(args.get("capsules").is_some(), "Supply source or capsules");
            ensure!(
                [
                    "mesh",
                    "bones",
                    "animation",
                    "animations",
                    "time",
                    "sheet_thickness"
                ]
                .iter()
                .all(|k| args.get(k).is_none()),
                "Model options require source"
            );
        }
        if let Some(list) = args["capsules"].as_array() {
            ensure!((1..=1024).contains(&list.len()), "Use 1..1024 capsules");
            for item in list {
                grid.capsule(serde_json::from_value(item.clone()).context("Invalid capsule")?)?;
            }
        }
        let filled: u32 = grid.bits.iter().map(|n| n.count_ones()).sum();
        Ok(
            json!({"size":grid.size,"origin":grid.origin,"density":grid.density,
                  "filled":filled,"bits":STANDARD.encode(&grid.bits)}),
        )
    }
}

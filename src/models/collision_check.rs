use crate::{
    App,
    scene::{Cube, Scene, Vertex as Point, cross, dot, sub},
    uv::{NAMES, VERTS},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

const EPS: f64 = 1e-8;
const MASKS: [usize; 3] = [4, 2, 1];

struct Settings {
    tolerance: f64,
    coplanar: f64,
    gap: f64,
    limit: usize,
}

struct Body<'a> {
    cube: &'a Cube,
    index: usize,
    vertices: &'a [Point; 8],
    low: Point,
    high: Point,
    center: Point,
    edges: [Point; 3],
    directions: [Point; 3],
    normals: [Point; 3],
    epsilon: f64,
    flat: bool,
}

enum Issue {
    Intersection(f64),
    Fighting(usize, usize, f64),
    Gap(f64),
}

struct Report {
    settings: Settings,
    started: Instant,
    time: f64,
    swept: usize,
    candidates: usize,
    intersections: usize,
    fighting: usize,
    gaps: usize,
    issues: Vec<Value>,
}

fn settings(args: &Value) -> Result<Settings> {
    let number = |name: &str, default: f64, maximum: f64| -> Result<f64> {
        let n = args[name].as_f64().unwrap_or(default);
        ensure!(
            (0.0..=maximum).contains(&n),
            "Expected {name} in 0..{maximum}"
        );
        Ok(n)
    };
    let limit = args["limit"].as_u64().unwrap_or(20);
    ensure!((1..=100).contains(&limit), "Expected limit in 1..100");
    Ok(Settings {
        tolerance: number("tolerance", 0.00001, 1.)?,
        coplanar: number("coplanar", 0.001, 1.)?,
        gap: number("gap", 0.05, 16.)?,
        limit: limit as usize,
    })
}

fn sample_times(args: &Value, scene: &Scene) -> Result<Vec<f64>> {
    let times = if let Some(list) = args["times"].as_array() {
        ensure!(args.get("time").is_none(), "Choose time or times");
        ensure!((1..=960).contains(&list.len()), "Use 1..960 times");
        list.iter()
            .map(|v| v.as_f64().context("Expected numeric time"))
            .collect::<Result<Vec<_>>>()?
    } else {
        vec![args["time"].as_f64().unwrap_or(0.)]
    };
    for &t in &times {
        scene.check_time(t)?;
    }
    Ok(times)
}

pub(crate) fn selected_cubes(args: &Value, cubes: &[Cube]) -> Result<Vec<usize>> {
    let Some(list) = args["bones"].as_array() else {
        return Ok((0..cubes.len()).collect());
    };
    ensure!((1..=256).contains(&list.len()), "Use 1..256 bones");
    let mut names = BTreeSet::new();
    for item in list {
        let name = item.as_str().context("Expected bone name")?;
        ensure!(names.insert(name), "Duplicate bone filter");
    }
    let mut found = BTreeSet::new();
    let mut selected = Vec::new();
    for (index, cube) in cubes.iter().enumerate() {
        if names.contains(cube.bone.as_str()) {
            found.insert(cube.bone.as_str());
            selected.push(index);
        }
    }
    ensure!(found == names, "Every selected bone must contain cubes");
    Ok(selected)
}

fn unit(v: Point) -> Point {
    let length = dot(v, v).sqrt();
    if length <= 1e-12 {
        [0.; 3]
    } else {
        v.map(|x| x / length)
    }
}

impl<'a> Body<'a> {
    fn new(index: usize, cube: &'a Cube, vertices: &'a [Point; 8]) -> Option<Self> {
        let edges = MASKS.map(|i| sub(vertices[i], vertices[0]));
        let directions = edges.map(unit);
        let normals = std::array::from_fn(|i| {
            let n = unit(cross(directions[(i + 1) % 3], directions[(i + 2) % 3]));
            if dot(n, directions[i]) < 0. {
                n.map(|v| -v)
            } else {
                n
            }
        });
        if normals == [[0.; 3]; 3] {
            return None;
        }
        let mut low = vertices[0];
        let mut high = vertices[0];
        for v in &vertices[1..] {
            for i in 0..3 {
                low[i] = low[i].min(v[i]);
                high[i] = high[i].max(v[i]);
            }
        }
        let magnitude = low.into_iter().chain(high).map(f64::abs).fold(0., f64::max);
        Some(Self {
            cube,
            index,
            vertices,
            low,
            high,
            center: std::array::from_fn(|i| (low[i] + high[i]) / 2.),
            edges,
            directions,
            normals,
            epsilon: EPS.max(16. * f64::EPSILON * magnitude),
            flat: dot(directions[0], normals[0]).abs() <= 1e-12,
        })
    }

    fn label(&self, face: Option<usize>) -> Value {
        let mut item =
            json!({"bone":self.cube.bone, "name":self.cube.name, "index":self.cube.index});
        if let Some(side) = face {
            item["face"] = json!(NAMES[side]);
        }
        item
    }

    fn normal(&self, side: usize) -> Point {
        let n = self.normals[side / 2];
        if side.is_multiple_of(2) {
            n.map(|v| -v)
        } else {
            n
        }
    }

    fn radius(&self, axis: Point) -> f64 {
        (dot(axis, self.edges[0]).abs()
            + dot(axis, self.edges[1]).abs()
            + dot(axis, self.edges[2]).abs())
            / 2.
    }
}

fn separation(a: &Body, b: &Body, pad: f64) -> f64 {
    let delta = sub(a.center, b.center);
    let mut best = f64::NEG_INFINITY;
    let mut test = |axis: Point| {
        if axis != [0.; 3] {
            best = best.max(dot(delta, axis).abs() - a.radius(axis) - b.radius(axis));
        }
        best > pad
    };
    for body in [a, b] {
        for &normal in &body.normals {
            if test(normal) {
                return best;
            }
            if body.flat && normal != [0.; 3] {
                for edge in body.directions {
                    if test(unit(cross(normal, edge))) {
                        return best;
                    }
                }
            }
        }
    }
    for u in a.directions {
        for v in b.directions {
            if test(unit(cross(u, v))) {
                return best;
            }
        }
    }
    best
}

fn segment_distance_squared(d: Point, u: Point, v: Point) -> f64 {
    let uu = dot(u, u);
    let vv = dot(v, v);
    let uv = dot(u, v);
    let du = dot(d, u);
    let dv = dot(d, v);
    let n = cross(u, v);
    let denom = dot(n, n);
    let first = if denom > uu * vv * 1e-24 {
        (dot(cross(v, d), n) / denom).clamp(0., 1.)
    } else {
        0.
    };
    let t = ((uv * first + dv) / vv).clamp(0., 1.);
    let s = ((uv * t - du) / uu).clamp(0., 1.);
    let delta = std::array::from_fn(|i| d[i] + u[i] * s - v[i] * t);
    dot(delta, delta)
}

fn corner_distance_squared(a: &Body, b: &Body) -> f64 {
    let mut best = f64::INFINITY;
    for (i, &normal) in b.normals.iter().enumerate() {
        if normal == [0.; 3] {
            continue;
        }
        let u = b.edges[(i + 1) % 3];
        let v = b.edges[(i + 2) % 3];
        let s = cross(v, normal);
        let t = cross(normal, u);
        let area = dot(u, s);
        for start in [0, MASKS[i]] {
            for point in a.vertices {
                let d = sub(*point, b.vertices[start]);
                if (0.0..=1.).contains(&(dot(d, s) / area))
                    && (0.0..=1.).contains(&(dot(d, t) / area))
                {
                    best = best.min(dot(d, normal).powi(2));
                }
            }
        }
    }
    best
}

fn closest_distance(a: &Body, b: &Body) -> f64 {
    let mut best = corner_distance_squared(a, b).min(corner_distance_squared(b, a));
    for (i, &u) in a.edges.iter().enumerate() {
        if a.directions[i] == [0.; 3] {
            continue;
        }
        for (j, &v) in b.edges.iter().enumerate() {
            if b.directions[j] == [0.; 3] {
                continue;
            }
            for start in VERTS[i * 2] {
                let point = a.vertices[start as usize];
                for end in VERTS[j * 2] {
                    let d = sub(point, b.vertices[end as usize]);
                    best = best.min(segment_distance_squared(d, u, v));
                }
            }
        }
    }
    best.sqrt()
}

fn face_distance(a: &Body, i: usize, b: &Body, j: usize, tolerance: f64) -> Option<f64> {
    let na = a.normal(i);
    let nb = b.normal(j);
    if dot(na, nb) < 0.99999 {
        return None;
    }
    let left = VERTS[i].map(|v| a.vertices[v as usize]);
    let right = VERTS[j].map(|v| b.vertices[v as usize]);
    let mut distance: f64 = 0.;
    for k in 0..4 {
        distance = distance
            .max(dot(sub(left[k], right[0]), nb).abs())
            .max(dot(sub(right[k], left[0]), na).abs());
    }
    let epsilon = a.epsilon.max(b.epsilon);
    if distance > tolerance + epsilon {
        return None;
    }
    for corners in [&left, &right] {
        for k in [1, 3] {
            let axis = unit(cross(na, sub(corners[k], corners[0])));
            let interval = |points: &[Point; 4]| {
                let mut lo = f64::INFINITY;
                let mut hi = f64::NEG_INFINITY;
                for &p in points {
                    let x = dot(sub(p, left[0]), axis);
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
                (lo, hi)
            };
            let (l1, h1) = interval(&left);
            let (l2, h2) = interval(&right);
            if h1.min(h2) - l1.max(l2) <= epsilon {
                return None;
            }
        }
    }
    Some(distance)
}

fn sweep_axis(bodies: &[Body], pad: f64) -> usize {
    let mut score = -1.;
    let mut best = 0;
    for i in 0..3 {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        let mut width = 0.;
        for body in bodies {
            low = low.min(body.low[i]);
            high = high.max(body.high[i]);
            width += body.high[i] - body.low[i] + pad;
        }
        if (high - low) / width > score {
            score = (high - low) / width;
            best = i;
        }
    }
    best
}

impl Report {
    fn record(&mut self, a: &Body, b: &Body, issue: Issue) {
        let (kind, key, amount, left, right) = match issue {
            Issue::Intersection(depth) => {
                self.intersections += 1;
                ("intersection", "depth", depth, None, None)
            }
            Issue::Fighting(i, j, distance) => {
                self.fighting += 1;
                ("z_fighting", "distance", distance, Some(i), Some(j))
            }
            Issue::Gap(distance) => {
                self.gaps += 1;
                ("gap", "distance", distance, None, None)
            }
        };
        if self.issues.len() < self.settings.limit {
            self.issues
                .push(json!({"type":kind, "time":self.time, "a":a.label(left),
                                   "b":b.label(right), (key):amount}));
        }
    }

    fn check_pair(&mut self, a: &Body, b: &Body, pad: f64) -> Result<()> {
        self.candidates += 1;
        ensure!(
            self.candidates <= 2_000_000,
            "Too many candidate pairs, narrow bones or times"
        );
        let sep = separation(a, b, pad);
        if sep > pad {
            return Ok(());
        }
        let epsilon = a.epsilon.max(b.epsilon);
        if !a.flat && !b.flat && sep < -self.settings.tolerance - epsilon {
            self.record(a, b, Issue::Intersection(-sep));
        } else if sep > epsilon && sep <= self.settings.gap + epsilon {
            let gap = closest_distance(a, b);
            if gap > epsilon && gap <= self.settings.gap + epsilon {
                self.record(a, b, Issue::Gap(gap));
            }
        }
        if sep <= self.settings.coplanar + epsilon {
            for (i, visible) in a.cube.faces.iter().enumerate() {
                if !visible {
                    continue;
                }
                for (j, other) in b.cube.faces.iter().enumerate() {
                    if *other && let Some(d) = face_distance(a, i, b, j, self.settings.coplanar) {
                        self.record(a, b, Issue::Fighting(i, j, d));
                    }
                }
            }
        }
        Ok(())
    }

    fn budget(&self) -> Result<()> {
        ensure!(
            self.swept <= 16_000_000 && self.started.elapsed() <= Duration::from_secs(10),
            "Collision check budget exceeded, narrow bones or times"
        );
        Ok(())
    }

    fn sweep(&mut self, bodies: &mut [Body]) -> Result<()> {
        if bodies.len() < 2 {
            return Ok(());
        }
        let epsilon = bodies.iter().map(|b| b.epsilon).fold(EPS, f64::max);
        let pad = self.settings.coplanar.max(self.settings.gap) + epsilon;
        let axis = sweep_axis(bodies, pad);
        bodies.sort_unstable_by(|a, b| {
            a.low[axis]
                .total_cmp(&b.low[axis])
                .then(a.index.cmp(&b.index))
        });
        for (index, a) in bodies.iter().enumerate() {
            for b in &bodies[index + 1..] {
                if b.low[axis] > a.high[axis] + pad {
                    break;
                }
                self.swept += 1;
                if self.swept.is_multiple_of(512) {
                    self.budget()?;
                }
                if (0..3).any(|i| a.low[i] > b.high[i] + pad || b.low[i] > a.high[i] + pad) {
                    continue;
                }
                if a.index < b.index {
                    self.check_pair(a, b, pad)?;
                } else {
                    self.check_pair(b, a, pad)?;
                }
            }
        }
        self.budget()
    }
}

impl App {
    pub(crate) fn collision_check(&self, args: &Value) -> Result<Value> {
        let mut report = Report {
            settings: settings(args)?,
            started: Instant::now(),
            time: 0.,
            swept: 0,
            candidates: 0,
            intersections: 0,
            fighting: 0,
            gaps: 0,
            issues: Vec::new(),
        };
        let scene = self.local_scene(args)?;
        let times = sample_times(args, &scene)?;
        ensure!(
            scene.cubes.len() * times.len() <= 2_000_000,
            "Too many cube samples, reduce times"
        );
        let selected = selected_cubes(args, &scene.cubes)?;
        for &time in &times {
            report.budget()?;
            report.time = time;
            let world = scene.world(time)?;
            let mut bodies: Vec<_> = selected
                .iter()
                .filter_map(|&i| Body::new(i, &scene.cubes[i], &world[i]))
                .collect();
            report.sweep(&mut bodies)?;
        }
        report.budget()?;
        let count = report.intersections + report.fighting + report.gaps;
        Ok(json!({
            "ok": count == 0, "cubes": selected.len(), "samples": times.len(),
            "candidates": report.candidates, "intersections": report.intersections,
            "z_fighting": report.fighting, "gaps": report.gaps, "issue_count": count,
            "truncated": count > report.issues.len(), "issues": report.issues
        }))
    }
}

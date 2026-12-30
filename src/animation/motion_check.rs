use crate::{
    App,
    scene::{Cube, Scene, Transform, Vertex, dot, sub},
    storage::text,
    uv::vector,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

struct Point {
    bone: Option<usize>,
    local: Vertex,
    first: Vertex,
    last: Vertex,
    max_step: f64,
    step_end: usize,
    epsilon: f64,
}

struct Pair {
    a: usize,
    b: usize,
    distance: f64,
    tolerance: f64,
    low: f64,
    high: f64,
    error: f64,
    worst_time: f64,
}

fn sample_times(args: &Value, scene: &Scene) -> Result<Vec<f64>> {
    ensure!(scene.animated, "Choose an animation for motion_check");
    let times = if let Some(list) = args["times"].as_array() {
        ensure!(args.get("samples").is_none(), "Choose times or samples");
        ensure!((2..=960).contains(&list.len()), "Use 2..960 times");
        list.iter()
            .map(|v| v.as_f64().context("Expected numeric time"))
            .collect::<Result<Vec<_>>>()?
    } else {
        let count = args["samples"].as_u64().unwrap_or(33);
        ensure!((2..=960).contains(&count), "Use 2..960 samples");
        let length = scene
            .duration
            .context("Specify times for a clip without duration")?;
        (0..count)
            .map(|i| length * (i as f64 / (count - 1) as f64))
            .collect()
    };
    for &time in &times {
        scene.check_time(time)?;
    }
    ensure!(
        times.windows(2).all(|pair| pair[0] < pair[1]),
        "Times must be strictly increasing"
    );
    ensure!(
        scene.ids.len() * times.len() <= 4_000_000,
        "Too many bone samples, reduce times or samples"
    );
    Ok(times)
}

fn threshold(args: &Value, name: &str) -> Result<Option<f64>> {
    args.get(name)
        .map(|v| {
            v.as_f64()
                .filter(|n| n.is_finite() && *n >= 0.)
                .with_context(|| format!("Expected nonnegative {name}"))
        })
        .transpose()
}

fn cube_point(cube: &Cube, offset: Option<&Value>) -> Result<Vertex> {
    let offset = offset.map(vector::<3>).transpose()?.unwrap_or([0.; 3]);
    ensure!(
        offset.iter().all(|v| v.abs() <= 0.5),
        "Cube offsets must be in -0.5..0.5"
    );
    let origin = cube.points[0];
    let mut point = origin;
    for (axis, coordinate) in offset.into_iter().enumerate() {
        let edge = sub(cube.points[4 >> axis], origin);
        for i in 0..3 {
            point[i] += (coordinate + 0.5) * edge[i];
        }
    }
    Ok(point)
}

fn points(args: &Value, scene: &Scene) -> Result<Vec<Point>> {
    let list = args["points"].as_array().context("Expected points")?;
    ensure!((1..=256).contains(&list.len()), "Use 1..256 points");
    let cubes: BTreeMap<_, _> = scene
        .cubes
        .iter()
        .map(|cube| ((cube.owner, cube.index), cube))
        .collect();
    let mut points = Vec::with_capacity(list.len());
    for spec in list {
        let fields = spec.as_object().context("Expected a point object")?;
        let (bone, local) = if let Some(position) = fields.get("position") {
            ensure!(fields.len() == 1, "Fixed points only accept position");
            let pos: Vertex =
                serde_json::from_value(position.clone()).context("Expected position XYZ")?;
            (None, pos)
        } else {
            ensure!(
                fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "bone" | "cube" | "offset")),
                "Unknown point option"
            );
            let name = text(spec, "bone")?;
            let owner = *scene.ids.get(name).context("Unknown point bone")?;
            let local = if let Some(id) = fields.get("cube") {
                let index = id
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .context("Expected a cube index")?;
                let cube = cubes
                    .get(&(owner, index))
                    .context("Unknown point cube in bone")?;
                cube_point(cube, fields.get("offset"))?
            } else {
                ensure!(!fields.contains_key("offset"), "Offset requires a cube");
                scene.pivot(owner)
            };
            (Some(owner), local)
        };
        points.push(Point {
            bone,
            local,
            first: [0.; 3],
            last: [0.; 3],
            max_step: 0.,
            step_end: 1,
            epsilon: 1e-8,
        });
    }
    Ok(points)
}

fn pairs(args: &Value, point_count: usize) -> Result<Vec<Pair>> {
    let Some(list) = args["pairs"].as_array() else {
        return Ok(Vec::new());
    };
    ensure!(list.len() <= 512, "Use at most 512 pairs");
    let mut pairs = Vec::with_capacity(list.len());
    for spec in list {
        let fields = spec.as_object().context("Expected a pair object")?;
        ensure!(
            fields
                .keys()
                .all(|k| matches!(k.as_str(), "a" | "b" | "distance" | "tolerance")),
            "Unknown pair option"
        );
        let index = |name: &str| -> Result<usize> {
            let idx = spec[name].as_u64().context("Expected pair index")?;
            ensure!(idx < point_count as u64, "Point index outside points");
            Ok(idx as usize)
        };
        pairs.push(Pair {
            a: index("a")?,
            b: index("b")?,
            distance: threshold(spec, "distance")?.unwrap_or(0.),
            tolerance: threshold(spec, "tolerance")?.unwrap_or(0.001),
            low: f64::INFINITY,
            high: 0.,
            error: -1.,
            worst_time: 0.,
        });
    }
    Ok(pairs)
}

fn distance(a: Vertex, b: Vertex) -> f64 {
    let delta = sub(a, b);
    dot(delta, delta).sqrt()
}

impl Point {
    fn observe(&mut self, frame: usize, poses: &[Transform]) -> Result<()> {
        let world = match self.bone {
            Some(id) => poses[id].apply(self.local),
            None => self.local,
        };
        ensure!(
            world.iter().all(|n| n.abs() <= 1e9),
            "Point outside world range"
        );
        let magnitude = world.into_iter().map(f64::abs).fold(0., f64::max);
        self.epsilon = self.epsilon.max(16. * f64::EPSILON * magnitude);
        if frame == 0 {
            self.first = world;
        } else {
            let step = distance(self.last, world);
            if step > self.max_step {
                self.max_step = step;
                self.step_end = frame;
            }
        }
        self.last = world;
        Ok(())
    }
}

impl Pair {
    fn measure(&mut self, time: f64, points: &[Point]) {
        let length = distance(points[self.a].last, points[self.b].last);
        self.low = self.low.min(length);
        self.high = self.high.max(length);
        let error = (length - self.distance).abs();
        if error > self.error {
            self.error = error;
            self.worst_time = time;
        }
    }
}

impl App {
    pub(crate) fn motion_check(&self, args: &Value) -> Result<Value> {
        let started = Instant::now();
        let limit = args["limit"].as_u64().unwrap_or(20);
        ensure!((1..=100).contains(&limit), "Expected limit in 1..100");
        let max_step = threshold(args, "max_step")?;
        let loop_tolerance = threshold(args, "loop_tolerance")?;
        let scene = self.local_scene(args)?;
        let times = sample_times(args, &scene)?;
        let mut points = points(args, &scene)?;
        let mut pairs = pairs(args, points.len())?;
        for (frame, &time) in times.iter().enumerate() {
            let poses = scene.pose(time)?;
            for point in &mut points {
                point.observe(frame, &poses)?;
            }
            for pair in &mut pairs {
                pair.measure(time, &points);
            }
            ensure!(
                started.elapsed() <= Duration::from_secs(10),
                "Motion check budget exceeded, reduce samples"
            );
        }
        let start = times[0];
        let end = times[times.len() - 1];
        let mut issues = Vec::new();
        let mut count = 0;
        let mut record = |item: Value| {
            count += 1;
            if issues.len() < limit as usize {
                issues.push(item);
            }
        };
        let mut point_rows = Vec::with_capacity(points.len());
        let mut pair_rows = Vec::with_capacity(pairs.len());
        let mut largest_step: f64 = 0.;
        let mut loop_error: f64 = 0.;
        for (index, point) in points.iter().enumerate() {
            let step = point.max_step;
            let from = times[point.step_end - 1];
            let to = times[point.step_end];
            let closure = distance(point.first, point.last);
            largest_step = largest_step.max(step);
            loop_error = loop_error.max(closure);
            let jump = max_step.is_some_and(|m| step > m + point.epsilon);
            let broken = loop_tolerance.is_some_and(|m| closure > m + point.epsilon);
            if jump {
                record(json!({"type":"step","point":index,"start":from,"time":to,
                              "distance":step,"max_step":max_step}));
            }
            if broken {
                record(json!({"type":"loop","point":index,"start":start,"time":end,
                              "distance":closure,"tolerance":loop_tolerance}));
            }
            point_rows.push(json!({"index":index,"first":point.first,"last":point.last,
                "max_step":step,"step_start":from,"step_end":to,
                "loop_error":closure,"ok":!jump && !broken}));
        }
        for (index, pair) in pairs.iter().enumerate() {
            let eps = points[pair.a].epsilon.max(points[pair.b].epsilon);
            let ok = pair.error <= pair.tolerance + eps;
            if !ok {
                record(json!({"type":"distance","pair":index,"a":pair.a,"b":pair.b,
                    "time":pair.worst_time,"error":pair.error,"tolerance":pair.tolerance}));
            }
            pair_rows.push(json!({"a":pair.a,"b":pair.b,"distance":pair.distance,
                "tolerance":pair.tolerance,"min":pair.low,"max":pair.high,"max_error":pair.error,
                "worst_time":pair.worst_time,"ok":ok}));
        }
        Ok(json!({
            "ok":count==0, "animation":scene.animation, "samples":times.len(),
            "start":start, "end":end, "max_step":largest_step, "loop_error":loop_error,
            "points":point_rows,"pairs":pair_rows,"issues":issues,
            "issue_count":count,"truncated":count>issues.len()
        }))
    }
}

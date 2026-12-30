use crate::{App, storage::text};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

type Point = [f64; 3];

enum Marker {
    Fixed(Point),
    Local(usize, Point),
}

struct Span {
    a: usize,
    b: usize,
    distance: f64,
    tolerance: f64,
    low: f64,
    high: f64,
    error: f64,
    worst_time: f64,
}

fn markers(args: &Value) -> Result<(Vec<Marker>, Vec<String>)> {
    let list = args["points"].as_array().context("Expected points")?;
    ensure!((1..=256).contains(&list.len()), "Use 1..256 points");
    let mut targets = Vec::new();
    let mut points = Vec::new();
    for spec in list {
        let fields = spec.as_object().context("Expected a point object")?;
        if let Some(position) = fields.get("position") {
            ensure!(fields.len() == 1, "Fixed points only accept position");
            let xyz: Point =
                serde_json::from_value(position.clone()).context("Expected position XYZ")?;
            points.push(Marker::Fixed(xyz));
            continue;
        }
        ensure!(
            fields
                .keys()
                .all(|k| matches!(k.as_str(), "target" | "offset")),
            "Unknown point option"
        );
        let target = text(spec, "target")?;
        ensure!(target.len() <= 1024, "Target name too long");
        let offset: Point = match fields.get("offset") {
            None => [0.; 3],
            Some(v) => serde_json::from_value(v.clone()).context("Expected offset XYZ")?,
        };
        ensure!(
            offset.iter().all(|v| v.abs() <= 0.5),
            "Cube offsets must be in -0.5..0.5"
        );
        let index = targets.iter().position(|k| k == target).unwrap_or_else(|| {
            targets.push(target.to_owned());
            targets.len() - 1
        });
        points.push(Marker::Local(index, offset));
    }
    ensure!(!targets.is_empty(), "At least one point must have a target");
    Ok((points, targets))
}

fn spans(args: &Value, size: usize) -> Result<Vec<Span>> {
    let mut tests = Vec::new();
    let Some(list) = args["pairs"].as_array() else {
        return Ok(tests);
    };
    ensure!(list.len() <= 512, "Use at most 512 pairs");
    for pair in list {
        let fields = pair.as_object().context("Expected a pair object")?;
        ensure!(
            fields
                .keys()
                .all(|k| matches!(k.as_str(), "a" | "b" | "distance" | "tolerance")),
            "Unknown pair option"
        );
        let index = |field: &str| -> Result<usize> {
            let value = pair[field].as_u64().context("Expected pair index")?;
            ensure!(value < size as u64, "Point index outside points");
            Ok(value as usize)
        };
        let number = |field: &str, fallback: f64| -> Result<f64> {
            match fields.get(field) {
                None => Ok(fallback),
                Some(v) => v
                    .as_f64()
                    .filter(|x| *x >= 0.)
                    .context("Expected nonnegative distance and tolerance"),
            }
        };
        tests.push(Span {
            a: index("a")?,
            b: index("b")?,
            distance: number("distance", 0.)?,
            tolerance: number("tolerance", 0.001)?,
            low: f64::INFINITY,
            high: 0.,
            error: -1.,
            worst_time: 0.,
        });
    }
    Ok(tests)
}

fn world_points(points: &[Marker], poses: &[Value]) -> Result<Vec<Point>> {
    points
        .iter()
        .map(|point| {
            let (index, offset) = match point {
                Marker::Fixed(position) => return Ok(*position),
                Marker::Local(index, offset) => (index, offset),
            };
            let pose = poses.get(*index).context("Missing target pose")?;
            let mut xyz: Point =
                serde_json::from_value(pose["center"].clone()).context("Invalid world center")?;
            if *offset != [0.; 3] {
                let axes: [Point; 3] = serde_json::from_value(pose["axes"].clone())
                    .context("Offsets require a cube")?;
                for (axis, amount) in axes.iter().zip(offset) {
                    for (value, step) in xyz.iter_mut().zip(axis) {
                        *value += amount * step;
                    }
                }
            }
            ensure!(
                xyz.iter().all(|n| n.is_finite()),
                "Invalid target transform"
            );
            Ok(xyz)
        })
        .collect()
}

impl Span {
    fn observe(&mut self, time: f64, xyz: &[Point]) -> Result<()> {
        let [dx, dy, dz]: Point = std::array::from_fn(|i| xyz[self.a][i] - xyz[self.b][i]);
        let length = dx.hypot(dy).hypot(dz);
        ensure!(length.is_finite(), "Invalid world distance");
        self.low = self.low.min(length);
        self.high = self.high.max(length);
        let error = (length - self.distance).abs();
        if error > self.error {
            self.error = error;
            self.worst_time = time;
        }
        Ok(())
    }

    fn result(&self) -> Value {
        json!({"a":self.a,"b":self.b,"distance":self.distance,"tolerance":self.tolerance,
               "min":self.low,"max":self.high,"max_error":self.error,"worst_time":self.worst_time,"ok":self.error<=self.tolerance})
    }
}

struct Legacy {
    targets: Vec<(usize, String)>,
    pages: Vec<(usize, usize)>,
}

impl Legacy {
    fn locate(app: &App, params: &Value, targets: &[String]) -> Result<Self> {
        let mut args = params.clone();
        args["limit"] = json!(1024);
        args["detail"] = json!("elements");
        let mut names = Vec::new();
        loop {
            args["offset"] = json!(names.len());
            let response = app.editor("scene", &args)?;
            let nodes = response["elements"]
                .as_array()
                .context("Missing scene elements")?;
            let total = response["total"]
                .as_u64()
                .context("Missing element count")?;
            ensure!(
                !nodes.is_empty() && total <= 200_000,
                "No accessible probe targets"
            );
            for node in nodes {
                names.push((
                    text(node, "id")?.to_owned(),
                    node["name"].as_str().unwrap_or_default().to_owned(),
                    node["type"] == "cube",
                ));
            }
            if names.len() as u64 >= total {
                break;
            }
        }
        let mut found = Vec::new();
        for key in targets {
            let index = if let Some(index) = names.iter().position(|(id, _, _)| id == key) {
                index
            } else {
                let mut matches = names
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, name, _))| name == key);
                let (index, _) = matches
                    .next()
                    .with_context(|| format!("Unknown target {key}"))?;
                ensure!(matches.next().is_none(), "Ambiguous target {key}, use UUID");
                index
            };
            ensure!(
                names[index].2,
                "Group origins require plugin 0.12.0. A fixed world position is also supported"
            );
            found.push((index, names[index].0.clone()));
        }
        let mut offsets: Vec<_> = found.iter().map(|(index, _)| *index).collect();
        offsets.sort_unstable();
        let mut pages: Vec<(usize, usize)> = Vec::new();
        for index in offsets {
            if let Some((start, last)) = pages.last_mut()
                && index - *last <= 32
                && index - *start < 1024
            {
                *last = index;
            } else {
                pages.push((index, index));
            }
        }
        Ok(Self {
            targets: found,
            pages,
        })
    }

    fn read_poses(&self, app: &App, params: &Value) -> Result<Vec<Value>> {
        let mut args = params.clone();
        args["pose"] = json!(true);
        let mut result = vec![Value::Null; self.targets.len()];
        for &(start, end) in &self.pages {
            args["offset"] = json!(start);
            args["limit"] = json!(end - start + 1);
            let page = app.editor("scene", &args)?;
            for (j, (index, id)) in self.targets.iter().enumerate() {
                if (start..=end).contains(index) {
                    let node = &page["elements"][index - start];
                    ensure!(node["id"] == *id, "Target changed while sampling");
                    result[j] = node["world"].clone();
                }
            }
        }
        Ok(result)
    }
}

impl App {
    pub(crate) fn pose_probe(&self, args: &Value) -> Result<Value> {
        let (points, targets) = markers(args)?;
        let mut checks = spans(args, points.len())?;
        let times = args["times"].as_array().context("Expected times")?;
        ensure!(
            (1..=960).contains(&times.len()) && times.len() * points.len() <= 65_536,
            "Use 1..960 times and at most 65536 point samples"
        );
        ensure!(
            times
                .iter()
                .all(|t| t.as_f64().is_some_and(|v| (0.0..=1000.0).contains(&v))),
            "Expected times in seconds within the editor timeline (0..1000)"
        );
        ensure!(
            !checks.is_empty() || args["samples"] != false,
            "Supply pairs or keep samples enabled"
        );
        if let Some(overlays) = args["overlays"].as_array() {
            ensure!(
                overlays.len() <= 8
                    && overlays
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
                "Use up to eight named overlays"
            );
        }
        let project = json!({"project":args["project"],"revision":args["revision"],"instance":args["instance"]});
        let mut begin = project.clone();
        begin["animation"] = args["animation"].clone();
        if let Some(overlays) = args.get("overlays") {
            begin["overlays"] = overlays.clone();
        }
        begin["probe"] = json!(targets);
        let session = self.editor("begin_capture", &begin)?;
        let release = json!({"token":session["token"],"instance":args["instance"]});
        let result = (|| -> Result<Value> {
            let length = session["length"].as_f64().context("Expected clip length")?;
            ensure!(
                times
                    .iter()
                    .all(|t| t.as_f64().is_some_and(|n| n <= length + 1e-6)),
                "Time outside clip"
            );
            ensure!(
                session["revision"] == args["revision"],
                "Capture revision changed"
            );
            let legacy = if session["probe"].is_array() {
                None
            } else {
                Some(Legacy::locate(self, &project, &targets)?)
            };
            let mut size = 0;
            let mut rows = Vec::new();
            let mut request = project.clone();
            request["token"] = json!(text(&session, "token")?);
            if legacy.is_some() {
                request["size"] = json!(64);
            }
            for time in times {
                request["time"] = time.clone();
                let mut reply = self.editor("capture_frame", &request)?;
                let poses = if let Some(source) = &legacy {
                    source.read_poses(self, &project)?
                } else {
                    reply["poses"]
                        .take()
                        .as_array_mut()
                        .map(std::mem::take)
                        .context("Missing world poses")?
                };
                ensure!(
                    poses.len() == targets.len(),
                    "Unexpected number of world poses"
                );
                let xyz = world_points(&points, &poses)?;
                for test in &mut checks {
                    test.observe(time.as_f64().context("Invalid time")?, &xyz)?;
                }
                size += xyz.len();
                if args["samples"] != false {
                    rows.push(json!({"time":time,"points":xyz}));
                }
            }
            Ok(json!({"ok":checks.iter().all(|c|c.error<=c.tolerance),
                "animation":args["animation"],"length":length,"frames":times.len(),"point_count":points.len(),
                "measurements":size,"mode":if legacy.is_some(){"scene"}else{"filtered"},
                "samples":rows,"pairs":checks.iter().map(Span::result).collect::<Vec<_>>()}))
        })();
        let finished = self.editor("end_capture", &release);
        let report = match result {
            Err(error) if finished.is_err() => {
                return Err(error.context(
                    "Pose sampling failed and the editor could not restore its timeline",
                ));
            }
            other => other?,
        };
        finished.context("Failed to restore Blockbench after pose sampling")?;
        Ok(report)
    }
}

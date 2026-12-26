use crate::{
    App,
    storage::{json_bytes, text},
    texture,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::f64::consts::{PI, SQRT_2, TAU};

type Point = [f64; 3];

struct Frame {
    center: Point,
    radius: f64,
    name: String,
    rings: [Vec<Value>; 2],
    rails: [Value; 4],
    core: Vec<Value>,
}

#[derive(Clone, Copy, Debug)]
struct Slice {
    x: f64,
    radius: f64,
}

#[derive(Clone, Copy, Debug)]
struct Rod {
    x: f64,
    y: f64,
    length: f64,
    angle: f64,
}

fn point(value: &Value) -> Result<Point> {
    let v: Point = serde_json::from_value(value.clone()).context("Expected XYZ coordinates")?;
    ensure!(
        v.iter().all(|n| n.is_finite() && n.abs() < 65536.),
        "Invalid frame coordinates"
    );
    Ok(v)
}

fn precise(n: f64) -> f64 {
    let rounded = (n * 1e7).round() / 1e7;
    if rounded == 0. { 0. } else { rounded }
}

fn piece_center(cube: &Value) -> Result<Point> {
    let pos = point(&cube["origin"])?;
    let size = point(&cube["size"])?;
    ensure!(
        size.iter().all(|v| *v > 0.),
        "Frame parts need positive dimensions"
    );
    Ok(std::array::from_fn(|i| pos[i] + size[i] * 0.5))
}

fn place(cube: &Value, center: Point, scale: f64) -> Result<Value> {
    let mut out = cube.clone();
    let size = point(&cube["size"])?.map(|n| precise(n * scale));
    let origin: Point = std::array::from_fn(|i| precise(center[i] - size[i] * 0.5));
    out["size"] = json!(size);
    out["origin"] = json!(origin);
    if out.get("pivot").is_some() {
        out["pivot"] = json!(center.map(precise));
    }
    Ok(out)
}

fn frame(model: &Value, selected: Option<&str>) -> Result<Frame> {
    let geometries = model["minecraft:geometry"]
        .as_array()
        .context("Expected GeckoLib geometry")?;
    ensure!(geometries.len() == 1, "Supply a single geometry");
    let bones = geometries[0]["bones"]
        .as_array()
        .context("Expected bones")?;
    let mut matches = bones
        .iter()
        .filter(|b| selected.is_none_or(|name| b["name"] == name));
    let bone = matches.next().context("Frame bone not found")?;
    ensure!(
        selected.is_none() || matches.next().is_none(),
        "Ambiguous frame name"
    );
    if let Some(rotation) = bone.get("rotation") {
        ensure!(
            point(rotation)? == [0.; 3],
            "Use a frame without bone rotation"
        );
    }
    let name = text(bone, "name")?.to_owned();
    ensure!(
        !name.starts_with("hyper_")
            && !["__proto__", "constructor", "prototype"].contains(&name.as_str()),
        "Reserved frame name"
    );
    let center = point(&bone["pivot"])?;
    let cubes = bone["cubes"].as_array().context("Expected frame cubes")?;
    ensure!(
        (20..=21).contains(&cubes.len()),
        "Frame must contain 12 rails, 8 joints and an optional central cube"
    );
    let mut parts = vec![];
    let mut radius = 0_f64;
    for cube in cubes {
        let rotation = cube
            .get("rotation")
            .map(point)
            .transpose()?
            .unwrap_or([0.; 3]);
        ensure!(
            cube["uv"].is_object()
                && rotation == [0.; 3]
                && cube.get("inflate").is_none_or(|v| v.as_f64() == Some(0.)),
            "Use axis-aligned cubes with explicit per-face UV and no inflate"
        );
        let p = piece_center(cube)?;
        let offset: Point = std::array::from_fn(|i| p[i] - center[i]);
        radius = radius.max(offset.iter().fold(0_f64, |m, v| m.max(v.abs())));
        parts.push((offset, cube));
    }
    ensure!(
        (0.05..=512.).contains(&radius),
        "Frame radius outside supported range"
    );
    let mut frame = Frame {
        center,
        radius,
        name,
        rings: std::array::from_fn(|_| vec![]),
        rails: std::array::from_fn(|_| Value::Null),
        core: vec![],
    };
    let mut used = std::collections::BTreeSet::new();
    for (offset, cube) in parts {
        let signs = offset.map(|v| {
            if v.abs() < 0.00001 {
                0_i8
            } else if v < 0. {
                -1
            } else {
                1
            }
        });
        ensure!(
            offset
                .iter()
                .all(|n| n.abs() < 0.00001 || (n.abs() - radius).abs() < 0.00001)
                && used.insert(signs),
            "Frame must be a regular cube centered at its pivot"
        );
        let zeros = signs.iter().filter(|v| **v == 0).count();
        ensure!(zeros != 2, "Unexpected face panel in frame");
        if zeros == 3 {
            frame.core.push(cube.clone());
            continue;
        }
        if zeros == 1 {
            let axis = signs
                .iter()
                .position(|v| *v == 0)
                .context("Rail has no axis")?;
            let size = point(&cube["size"])?;
            ensure!(
                size[axis] >= radius
                    && size[axis] <= 2.0 * radius
                    && size[(axis + 1) % 3] < radius
                    && size[(axis + 2) % 3] < radius,
                "Rail does not match the frame"
            );
        }
        if signs[0] == 0 {
            let corner = usize::from(signs[1] > 0) * 2 + usize::from(signs[2] > 0);
            frame.rails[corner] = cube.clone();
        } else {
            frame.rings[usize::from(signs[0] < 0)].push(cube.clone());
        }
    }
    ensure!(
        frame.rings.iter().all(|v| v.len() == 8) && frame.rails.iter().all(Value::is_object),
        "Incomplete outer cube"
    );
    Ok(frame)
}

fn project(phase: f64, radius: f64, depth: f64) -> [Slice; 4] {
    let (s, c) = phase.sin_cos();
    [(-1., 1.), (1., 1.), (1., -1.), (-1., -1.)].map(|(x, w)| {
        let r = radius * (depth - 1.) / (depth - x * s - w * c);
        Slice {
            x: r * (x * c - w * s),
            radius: r,
        }
    })
}

fn rod(slices: &[Slice; 4], index: usize) -> Rod {
    let a = slices[index];
    let b = slices[(index + 1) % 4];
    let dx = b.x - a.x;
    let dy = SQRT_2 * (b.radius - a.radius);
    Rod {
        x: 0.5 * (a.x + b.x),
        y: (a.radius + b.radius) / SQRT_2,
        length: dx.hypot(dy),
        angle: dy.atan2(dx),
    }
}

fn shape(source: &Value, frame: &Frame, depth: f64) -> Result<Value> {
    let outer = project(0., frame.radius, depth);
    let pivot = frame.center;
    let mut bones = vec![
        json!({"name":frame.name,"pivot":pivot}),
        json!({"name":"hyper_turn","parent":frame.name,"pivot":pivot,"cubes":frame.core}),
    ];
    for (i, slice) in outer.iter().enumerate() {
        let ratio = slice.radius / frame.radius;
        let mut center = pivot;
        center[0] = precise(pivot[0] - slice.x);
        let mut cubes = vec![];
        for cube in &frame.rings[usize::from(slice.x > 0.)] {
            let p = piece_center(cube)?;
            cubes.push(place(
                cube,
                [
                    center[0],
                    pivot[1] + (p[1] - pivot[1]) * ratio,
                    pivot[2] + (p[2] - pivot[2]) * ratio,
                ],
                ratio,
            )?);
        }
        bones.push(json!({"name":format!("hyper_slice_{i}"),"parent":"hyper_turn","pivot":center,"cubes":cubes}));
    }
    for (corner, angle) in [-135., 135., -45., 45.].iter().enumerate() {
        let guide = format!("hyper_axis_{corner}");
        bones.push(
            json!({"name":guide,"parent":"hyper_turn","pivot":pivot,"rotation":[-angle,0,0]}),
        );
        for i in 0..4 {
            let r = rod(&outer, i);
            let center = [pivot[0] - r.x, pivot[1] + r.y, pivot[2]].map(precise);
            let cube = place(&frame.rails[corner], center, r.length / (2. * frame.radius))?;
            bones.push(
                json!({"name":format!("hyper_rod_{corner}_{i}"),"parent":guide,"pivot":center,
                "rotation":[0,0,precise(r.angle.to_degrees())],"cubes":[cube]}),
            );
        }
    }
    let mut description = source["minecraft:geometry"][0]["description"].clone();
    ensure!(description.is_object(), "Missing description");
    description["identifier"] = json!("geometry.tesseract");
    Ok(
        json!({"format_version":"1.12.0","minecraft:geometry":[{"description":description,"bones":bones}]}),
    )
}

fn key(track: &mut Value, kind: &str, time: &str, v: Point) {
    track[kind][time] = json!({"vector":v.map(precise)});
}

fn motion(radius: f64, depth: f64, period: f64, steps: usize) -> Value {
    let base = project(0., radius, depth);
    let mut slices: [Value; 4] = std::array::from_fn(|_| json!({}));
    let mut rods: [Value; 4] = std::array::from_fn(|_| json!({}));
    let mut angles = std::array::from_fn::<_, 4, _>(|i| rod(&base, i).angle);
    let mut turn = json!({});
    let width = period.floor().to_string().len() + 7;
    for k in 0..=steps {
        let fraction = k as f64 / steps as f64;
        let pose = project(TAU * fraction, radius, depth);
        let raw = format!("{:0width$.6}", period * fraction);
        let t = raw.trim_end_matches('0');
        let time = if t.ends_with('.') {
            &raw[..t.len() + 1]
        } else {
            t
        };
        if k % (steps / 4) == 0 {
            key(&mut turn, "rotation", time, [360. * fraction, 0., 0.]);
        }
        for i in 0..4 {
            let a = base[i];
            let b = pose[i];
            key(&mut slices[i], "position", time, [a.x - b.x, 0., 0.]);
            key(&mut slices[i], "scale", time, [b.radius / a.radius; 3]);
            let first = rod(&base, i);
            let current = rod(&pose, i);
            angles[i] += ((current.angle - angles[i] + PI).rem_euclid(TAU)) - PI;
            key(
                &mut rods[i],
                "position",
                time,
                [first.x - current.x, current.y - first.y, 0.],
            );
            key(
                &mut rods[i],
                "rotation",
                time,
                [0., 0., (angles[i] - first.angle).to_degrees()],
            );
            key(
                &mut rods[i],
                "scale",
                time,
                [current.length / first.length; 3],
            );
        }
    }
    let mut bones = json!({"hyper_turn":turn});
    for i in 0..4 {
        bones[format!("hyper_slice_{i}")] = slices[i].take();
        for corner in 0..4 {
            bones[format!("hyper_rod_{corner}_{i}")] = rods[i].clone();
        }
    }
    json!({"format_version":"1.8.0","animations":{"tesseract_rotate":{"loop":true,"animation_length":period,"bones":bones}}})
}

impl App {
    pub fn tesseract(&self, a: &Value) -> Result<Value> {
        ensure!(
            a.get("source").is_none() || a.get("model").is_none(),
            "Choose source or model"
        );
        let source = if let Some(doc) = a.get("model") {
            doc.clone()
        } else {
            self.read_json(text(a, "source")?)?
        };
        let frame = frame(&source, a["bone"].as_str())?;
        let depth = a["depth"].as_f64().unwrap_or(3.);
        let steps = a["steps"].as_u64().unwrap_or(96);
        let period = a["period"].as_f64().unwrap_or(7.68);
        ensure!(
            (2.25..=8.).contains(&depth)
                && (0.25..=120.).contains(&period)
                && (32..=384).contains(&steps)
                && steps.is_multiple_of(4),
            "Use depth 2.25..8, period 0.25..120 and 32..384 steps divisible by 4"
        );
        let model = shape(&source, &frame, depth)?;
        let clips = motion(frame.radius, depth, period, steps as usize);
        let mut check = json!({"model":model,"limit":8});
        let mut files = vec![
            ("model.geo.json".to_owned(), json_bytes(&model)?),
            ("model.animation.json".to_owned(), json_bytes(&clips)?),
        ];
        if let Some(texture) = a["texture"].as_str() {
            let bitmap = texture::decode(&self.read(texture, &["png"])?)?;
            files.push(("texture.png".to_owned(), texture::encode(&bitmap)?));
            check["texture"] = json!(texture);
        }
        let report = self.uv_tool(&check, false)?;
        ensure!(
            report["out_of_bounds"] == 0 && report["degenerate"] == 0,
            "Invalid source UVs"
        );
        let mut out = self.folder(text(a, "out")?, files)?;
        out["report"] = report;
        out["animation"] = json!("tesseract_rotate");
        out["period"] = json!(period);
        out["steps"] = json!(steps);
        out["center"] = json!([-frame.center[0], frame.center[1], frame.center[2]]);
        out["radius"] = json!(frame.radius);
        out["depth"] = json!(depth);
        Ok(out)
    }
}

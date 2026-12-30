use anyhow::{Context, Result, ensure};
use blockbench_mcp::texture;
use blockbench_mcp::{App, json_bytes, text};
use serde::Deserialize;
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Break {
    edge: usize,
    start: f64,
    end: f64,
    cap: Point,
    bridge: Option<Point>,
}

fn contact(center: Point, size: Point, tile: Point) -> Result<Value> {
    let [u, v, width] = tile;
    ensure!(
        u >= 0. && v >= 0. && width >= 1.,
        "Expected a square contact tile [u,v,width]"
    );
    let origin: Point = std::array::from_fn(|i| precise(center[i] - size[i] / 2.));
    let [x, y, z] = size;
    let scale = width / x.max(y).max(z);
    let mut uv = json!({});
    for (sides, a, b) in [
        (["west", "east"], z, y),
        (["down", "up"], x, z),
        (["north", "south"], x, y),
    ] {
        let w = a * scale;
        let h = b * scale;
        for side in sides {
            uv[side] = json!({"uv":[u+(width-w)*0.5,v+(width-h)*0.5],"uv_size":[w,h]});
        }
    }
    Ok(json!({"origin":origin,"size":size.map(precise),"uv":uv}))
}

fn rail_slot(name: &str, cube: &Value, pivot: Point) -> Result<Option<(usize, usize)>> {
    if let Some(id) = name.strip_prefix("hyper_rod_") {
        let (corner, side) = id.split_once('_').context("Invalid rod name")?;
        return Ok(Some((
            16 + corner.parse::<usize>()? * 4 + side.parse::<usize>()?,
            0,
        )));
    }
    let Some(slice) = name.strip_prefix("hyper_slice_") else {
        return Ok(None);
    };
    let center = piece_center(cube)?;
    let dy = center[1] - pivot[1];
    let dz = center[2] - pivot[2];
    let base = slice.parse::<usize>()? * 4;
    Ok(if dy.abs() < 0.00001 {
        Some((base + usize::from(dz > 0.), 1))
    } else if dz.abs() < 0.00001 {
        Some((base + 2 + usize::from(dy > 0.), 2))
    } else {
        None
    })
}

fn split_rails(model: &mut Value, clips: &mut Value, breaks: &[Break], period: f64) -> Result<()> {
    let mut slots = std::collections::BTreeMap::new();
    for gap in breaks {
        ensure!(
            gap.edge < 32 && slots.insert(gap.edge, gap).is_none(),
            "Use unique edge indices 0..31"
        );
        ensure!(
            gap.start > 0. && gap.start < gap.end && gap.end < 1.,
            "Expected 0 < start < end < 1"
        );
    }
    let bones = model["minecraft:geometry"][0]["bones"]
        .as_array_mut()
        .context("Expected bones")?;
    let mut bridges = Vec::new();
    for bone in bones.iter_mut().skip(2) {
        let name = text(bone, "name")?.to_owned();
        let pivot = point(&bone["pivot"])?;
        let Some(parts) = bone.get_mut("cubes").and_then(Value::as_array_mut) else {
            continue;
        };
        for cube in std::mem::take(parts) {
            let Some((index, axis)) = rail_slot(&name, &cube, pivot)? else {
                parts.push(cube);
                continue;
            };
            let Some(gap) = slots.remove(&index) else {
                parts.push(cube);
                continue;
            };
            let size = point(&cube["size"])?;
            let length = size[axis];
            let thickness = size[(axis + 1) % 3].max(size[(axis + 2) % 3]);
            let cap = thickness * 1.16;
            let span = length * (gap.end - gap.start);
            ensure!(
                span > cap && length * gap.start > cap * 0.5 && length * (1. - gap.end) > cap * 0.5,
                "Gap and remaining rail must have room for both contacts on edge {index}"
            );
            let middle = piece_center(&cube)?;
            let at = |t: f64| {
                let mut p = middle;
                p[axis] += (t - 0.5) * length;
                p
            };
            parts.push(blockbench_mcp::crop_cube(&cube, axis, 0., gap.start)?);
            parts.push(blockbench_mcp::crop_cube(&cube, axis, gap.end, 1.)?);
            for t in [gap.start, gap.end] {
                parts.push(contact(at(t), [cap; 3], gap.cap)?);
            }
            if let Some(tile) = gap.bridge {
                let mut dims = [thickness * 0.32; 3];
                dims[axis] = span;
                let center = at((gap.start + gap.end) / 2.);
                let id = format!("hyper_contact_{index}");
                let beam = contact(center, dims, tile)?;
                bridges.push(
                    json!({"name":id,"parent":name,"pivot":center.map(precise),"cubes":[beam]}),
                );
                let mut track = json!({});
                for step in 0..=96 {
                    let phase = step as f64 / 96.;
                    let strength = 0.8 + 0.2 * (phase * TAU * 3. + index as f64).cos();
                    let distance = ((step + index * 19) % 96).abs_diff(48) as f64;
                    let mut scale = [strength * (distance / 4.).clamp(0.01, 1.); 3];
                    scale[axis] = 1.;
                    key(&mut track, "scale", &key_time(period, phase), scale);
                }
                clips["animations"]["tesseract_rotate"]["bones"][id] = track;
            }
        }
    }
    ensure!(slots.is_empty(), "Missing tesseract rail");
    bones.extend(bridges);
    Ok(())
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

fn key_time(period: f64, fraction: f64) -> String {
    let width = period.floor().to_string().len() + 7;
    let raw = format!("{:0width$.6}", period * fraction);
    let trimmed = raw.trim_end_matches('0');
    let length = trimmed.len() + usize::from(trimmed.ends_with('.'));
    raw[..length].to_owned()
}

fn motion(radius: f64, depth: f64, period: f64, steps: usize, phases: Option<&[f64]>) -> Value {
    let base = project(0., radius, depth);
    let mut slices: [Value; 4] = std::array::from_fn(|_| json!({}));
    let mut rods: [Value; 4] = std::array::from_fn(|_| json!({}));
    let mut angles = std::array::from_fn::<_, 4, _>(|i| rod(&base, i).angle);
    let mut turn = json!({});
    for k in 0..=steps {
        let fraction = k as f64 / steps as f64;
        let angle = phases.map_or(360. * fraction, |values| values[k]);
        let pose = project(
            phases.map_or(TAU * fraction, |_| angle.to_radians()),
            radius,
            depth,
        );
        let time = &key_time(period, fraction);
        if phases.is_some() || k % (steps / 4) == 0 {
            key(&mut turn, "rotation", time, [angle, 0., 0.]);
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

pub fn tesseract(app: &App, a: &Value) -> Result<Value> {
    let source = &a["model"];
    let frame = frame(source, a["bone"].as_str())?;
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
    let phases: Option<Vec<f64>> = a
        .get("phase_degrees")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?;
    if let Some(values) = &phases {
        ensure!(
            values.len() == steps as usize + 1
                && values[0] == 0.
                && values[steps as usize] == 360.
                && values.windows(2).all(|p| (p[1] - p[0]).abs() <= 15.),
            "phase_degrees must contain steps+1 samples from 0 to 360, at most 15 degrees apart"
        );
    }
    let breaks: Vec<Break> = a
        .get("breaks")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    let mut model = shape(source, &frame, depth)?;
    let mut clips = motion(
        frame.radius,
        depth,
        period,
        steps as usize,
        phases.as_deref(),
    );
    if !breaks.is_empty() {
        split_rails(&mut model, &mut clips, &breaks, period)?;
    }
    let mut check = json!({"model":model,"limit":8});
    let mut files = vec![
        ("model.geo.json".to_owned(), json_bytes(&model)?),
        ("model.animation.json".to_owned(), json_bytes(&clips)?),
    ];
    if let Some(texture) = a["texture"].as_str() {
        let bitmap = texture::decode(&app.read(texture, &["png"])?)?;
        files.push(("texture.png".to_owned(), texture::encode(&bitmap)?));
        check["texture"] = json!(texture);
    }
    let report = app.uv_tool(&check, false)?;
    ensure!(
        report["out_of_bounds"] == 0 && report["degenerate"] == 0,
        "Invalid source UVs"
    );
    let mut out = app.folder(text(a, "out")?, files)?;
    out["report"] = report;
    out["animation"] = json!("tesseract_rotate");
    out["period"] = json!(period);
    out["steps"] = json!(steps);
    out["center"] = json!([-frame.center[0], frame.center[1], frame.center[2]]);
    out["radius"] = json!(frame.radius);
    out["depth"] = json!(depth);
    if !breaks.is_empty() {
        out["breaks"] = json!(breaks.len());
        out["bridges"] = json!(breaks.iter().filter(|b| b.bridge.is_some()).count());
    }
    Ok(out)
}

use crate::glow::{composite, mix, radiance};
use anyhow::{Context, Result, ensure};
use blockbench_mcp::texture;
use blockbench_mcp::{App, json_bytes, text, texture::Pixel};
use image::RgbaImage;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Point = [f64; 3];
type Triangle = [usize; 3];

fn offset(a: Point, b: Point, factor: f64) -> Point {
    std::array::from_fn(|i| a[i] + b[i] * factor)
}

fn length([x, y, z]: Point) -> f64 {
    x.hypot(y).hypot(z)
}

fn unit(p: Point) -> Point {
    let n = length(p);
    p.map(|x| x / n)
}

fn midpoint(a: Point, b: Point) -> Point {
    offset(a, b, 1.).map(|x| x * 0.5)
}

fn topology(detail: u64) -> (Vec<Point>, Vec<Triangle>) {
    let phi = 0.5 * (1. + 5.0_f64.sqrt());
    let mut points = Vec::new();
    for a in [-1., 1.] {
        for b in [-phi, phi] {
            points.extend([[a, b, 0.], [b, 0., a], [0., a, b]]);
        }
    }
    let mut faces = Vec::new();
    let mut nodes = BTreeMap::new();
    for i in 0..10 {
        for j in i + 1..11 {
            for k in j + 1..12 {
                let pairs = [[i, j], [j, k], [i, k]];
                if pairs
                    .iter()
                    .any(|&[a, b]| length(offset(points[a], points[b], -1.)) > 2.001)
                {
                    continue;
                }
                if detail == 0 {
                    faces.push([i, j, k]);
                    continue;
                }
                let [ab, bc, ac] = pairs.map(|edge| {
                    *nodes.entry(edge).or_insert_with(|| {
                        let p = midpoint(points[edge[0]], points[edge[1]]);
                        points.push(p);
                        points.len() - 1
                    })
                });
                faces.extend([[ab, ac, i], [ab, bc, j], [bc, ac, k], [ab, bc, ac]]);
            }
        }
    }
    (points.into_iter().map(unit).collect(), faces)
}

fn orientation(x: Point, y: Point) -> Point {
    let normal_z = x[0] * y[1] - x[1] * y[0];
    let span = x[0].hypot(x[1]);
    let (roll, yaw) = if span < 1e-8 {
        (0., (-y[0]).atan2(y[1]))
    } else {
        (y[2].atan2(normal_z), x[1].atan2(x[0]))
    };
    [-roll, x[2].atan2(span), yaw].map(|v| v.to_degrees())
}

fn panel_map(
    base: &mut RgbaImage,
    light: &mut RgbaImage,
    tile: u32,
    height: f64,
    color: Pixel,
    glass: f64,
) {
    for y in 0..height.ceil() as u32 {
        for x in 0..48 {
            let tx = (f64::from(x) + 0.5 - 24.).abs();
            let ty = f64::from(y) + 0.5;
            let edge = (ty * 24. / height - tx).min(height - ty);
            if edge < 0. {
                continue;
            }
            let rim = if edge < 1.5 {
                2.5
            } else if edge < 3. {
                1.5
            } else {
                1.
            };
            let glint = if (6.0..8.0).contains(&edge) && (0.46..0.67).contains(&(ty / height)) {
                1.8
            } else {
                1.
            };
            let amount = (rim * glint * glass).min(1.);
            let mut pigment = color;
            pigment[3] = (amount * 255.).round() as u8;
            base.put_pixel(tile + x, 1 + y, pigment);
            light.put_pixel(tile + x, 1 + y, radiance(color, amount * 0.36));
        }
    }
}

fn section(
    name: String,
    center: Point,
    position: Point,
    size: Point,
    rotation: Point,
    uv: Value,
) -> Value {
    let [x, y, z] = position;
    let pivot = offset(center, [-x, y, z], 1.);
    json!({"name":name, "origin":offset(pivot,size,-0.5),"size":size,"pivot":pivot,"rotation":rotation,"uv":uv})
}

fn box_uv(size: Point, tile: u32) -> Value {
    let scale = 12. / size[0];
    let mut uv = json!({});
    for (sides, a, b) in [
        (["north", "south"], 0, 1),
        (["up", "down"], 0, 2),
        (["west", "east"], 2, 1),
    ] {
        for side in sides {
            uv[side] = json!({"uv":[tile,48],"uv_size":[size[a]*scale,size[b]*scale]});
        }
    }
    uv
}

fn spin_clip(period: f64, tilt: f64) -> Value {
    let mut keys = json!({});
    for step in 0..=8 {
        let time = format!("{:.8}", period * f64::from(step) / 8.);
        keys[time] = json!({"vector":[0, -45 * step, 0]});
    }
    let mut tracks = json!({});
    if tilt > 0. {
        let mut axis = json!({});
        for step in 0..=128 {
            let phase = std::f64::consts::TAU * f64::from(step) / 128.;
            let time = format!("{:.8}", period * f64::from(step) / 128.);
            let pitch = -tilt * phase.sin();
            let roll = tilt * (2. / 3.) * (2. * phase).sin();
            let value = [pitch, 0., roll].map(|v| (v * 1e8).round() / 1e8);
            axis[time] = json!({"vector":value});
        }
        tracks["shield"] = json!({"rotation":axis});
        tracks["shield_rotor"] = json!({"rotation":keys});
    } else {
        tracks["shield"] = json!({"rotation":keys});
    }
    json!({"format_version":"1.8.0","animations":{"shield_spin":{
        "loop":true,"animation_length":period,"bones":tracks
    }}})
}

fn contact_ink(band: u32, hue: Pixel, accent: Pixel, side: Option<f64>) -> (Pixel, Pixel) {
    let fraction = f64::from(band) / 13.;
    let core = (1. - fraction * 2.).max(0.).powf(1.5);
    let lip = match (band, side) {
        (12, None) => 0.18,
        (11, None) => 0.06,
        _ => 0.,
    };
    let color = mix(hue, accent, core + lip);
    let (opacity, gain, floor) = match side {
        Some(coverage) => (coverage * 0.86, coverage * 0.61, 0.29),
        None => (1., 1., 0.07),
    };
    let mut pigment = radiance(color, 1.10 - fraction * 0.24 + lip);
    let alpha = (1. - fraction).powf(1.45) * (1. - floor) + floor + lip;
    pigment[3] = (255. * alpha * opacity).round() as u8;
    let glow = radiance(
        color,
        (0.42 * (1. - fraction).powi(2) + 0.035 + lip * 0.57) * gain,
    );
    (pigment, glow)
}

fn contact_patch(
    center: Point,
    radius: f64,
    angle: f64,
    base: &mut RgbaImage,
    light: &mut RgbaImage,
    hue: Pixel,
    accent: Pixel,
) -> Value {
    let angle = angle.to_radians();
    let step = radius * angle.sin() / 14.;
    let depth = |band: f64| (radius.powi(2) - (step * band).powi(2)).sqrt();
    let layers = |pixels: u32| {
        let scale = f64::from(pixels) / step;
        let high = (radius * 0.164 * scale).ceil() as u32;
        let low = (radius * (1.085 - angle.cos()) * scale).ceil() as u32;
        (high, low + high)
    };
    let density = if layers(2).1 <= 24 { 2 } else { 1 };
    let (peak, rows) = layers(density);
    let cell = step / f64::from(density);
    let top = radius + cell * f64::from(peak);
    let mut cubes = Vec::new();
    let face = |x, y, w, h| json!({"uv":[x, y],"uv_size":[w, h]});
    let across = if density == 2 { 2 } else { 4 };
    let slice_pos = |index: u32| {
        (
            1 + index % across * 32 * density,
            193 + index / across * (rows + 2),
        )
    };
    let mut ranges = Vec::new();
    for band in 0..14_u32 {
        let ring = f64::from(band);
        let neck = (1. - ring / 6.).max(0.).powi(2) * 0.15 * radius;
        let outer = depth(ring) + radius * 0.014 + neck;
        let inner = depth(ring + 1.) - radius * 0.085;
        let start = ((top - outer) / cell).round() as u32;
        let end = ((top - inner) / cell).round() as u32;
        ranges.push((start, end));
        let tile = face(1 + band % 4 * 32, 65 + band / 4 * 32, 28, 28);
        let size = [28. * step, 28. * step, f64::from(end - start) * cell];
        let middle = [0., 0., top - f64::from(start + end) * cell * 0.5];
        cubes.push(section(
            format!("mantle_ring_{band}"),
            center,
            middle,
            size,
            [0.; 3],
            json!({"north":tile,"south":tile}),
        ));
    }
    let band_at = |x: u32, y: i32| (f64::from(x) - 13.5).hypot(f64::from(y) - 13.5).floor() as u32;
    for y in 0..28_u32 {
        let index = y.min(27 - y);
        let (u, v) = slice_pos(index);
        let tile = face(u, v, 28 * density, rows);
        let z = top - f64::from(rows) * cell * 0.5;
        let offset = (f64::from(y) - if y < 14 { 14. } else { 13. }) * step;
        let size = [28. * step, f64::from(rows) * cell, step * 0.002];
        for (axis, position, roll) in [("x", [offset, 0., z], 90.), ("y", [0., offset, z], 0.)] {
            cubes.push(section(
                format!("mantle_{axis}_{y}"),
                center,
                position,
                size,
                [-90., 0., roll],
                json!({"north":tile,"south":tile}),
            ));
        }
        for x in 0..28_u32 {
            let band = band_at(x, y as i32);
            let Some(&(first, last)) = ranges.get(band as usize) else {
                continue;
            };
            let (ink, glow) = contact_ink(band, hue, accent, None);
            let tx = 1 + band % 4 * 32 + x;
            let ty = 65 + band / 4 * 32 + y;
            base.put_pixel(tx, ty, ink);
            light.put_pixel(tx, ty, glow);
            if y < 14 {
                let next = band_at(x, y as i32 - 1);
                let (a, b) = ranges.get(next as usize).copied().unwrap_or((0, 0));
                for row in 0..rows {
                    let edge = match ((first..last).contains(&row), (a..b).contains(&row)) {
                        (true, false) => band,
                        (false, true) => next,
                        _ => continue,
                    };
                    let z = top - (f64::from(row) + 0.5) * cell;
                    let gap = depth(f64::from(x) - 13.5) - z;
                    let coverage = (1.12 - gap / (radius * 0.145)).clamp(0.06, 1.);
                    let (ink, glow) = contact_ink(edge, hue, accent, Some(coverage));
                    for dx in 0..density {
                        let col = u + x * density + dx;
                        base.put_pixel(col, v + row, ink);
                        light.put_pixel(col, v + row, glow);
                    }
                }
            }
        }
    }
    json!({"name":"shield_contact","pivot":offset(center,[0.,0.,1.],radius),"cubes":cubes})
}

pub(crate) fn geodesic_shell(app: &App, args: &Value) -> Result<Value> {
    let radius = args["radius"].as_f64().context("Expected radius")?;
    let width = args["strut"].as_f64().unwrap_or(radius * 0.018);
    let glass = args["glass"].as_f64().unwrap_or(0.06);
    ensure!((0.1..=2048.).contains(&radius), "Radius must be 0.1..2048");
    ensure!(
        (0.001..=0.15).contains(&(width / radius)),
        "Strut must be 0.001..0.15 times radius"
    );
    ensure!((0.0..=1.0).contains(&glass), "Glass must be in 0..1");
    let center: Point = match args.get("center") {
        Some(p) => serde_json::from_value(p.clone()).context("Expected center XYZ")?,
        None => [0.; 3],
    };
    ensure!(
        center.iter().all(|v| v.abs() <= 65536.),
        "Center out of range"
    );
    let color = texture::color(args["color"].as_str().unwrap_or("9168e8"))?;
    let accent = texture::color(args["accent"].as_str().unwrap_or("bdeaff"))?;
    let frame = match args.get("frame_color") {
        Some(value) => {
            let ink = texture::color(value.as_str().context("Expected frame_color as RGB hex")?)?;
            ensure!(ink[3] == 255, "Use an opaque frame_color");
            Some(ink)
        }
        None => None,
    };
    let spin = args["spin_period"].as_f64();
    let tilt = args["spin_tilt"].as_f64().unwrap_or(0.);
    ensure!(
        (0.0..=60.).contains(&tilt) && (tilt == 0. || spin.is_some()),
        "Spin tilt must be 0..60 degrees and requires spin_period"
    );
    let contact = args["contact_angle"].as_f64();
    if let Some(period) = spin {
        ensure!(
            (0.1..=600.).contains(&period),
            "Spin period must be 0.1..600 seconds"
        );
    }
    if let Some(angle) = contact {
        ensure!(
            (5.0..=60.).contains(&angle),
            "Contact angle must be 5..60 degrees"
        );
    }
    ensure!(
        contact.is_some() || !args["contact_color"].is_string(),
        "Contact color requires a contact angle"
    );
    ensure!(
        color[3] == 255 && accent[3] == 255,
        "Use opaque frame colors"
    );
    let detail = args["detail"].as_u64().unwrap_or(1);
    ensure!(detail <= 1, "Expected detail 0 or 1");
    let (points, faces) = topology(detail);
    let points: Vec<_> = points.into_iter().map(|p| p.map(|v| v * radius)).collect();
    let mut edges = BTreeSet::new();
    let mut panels = Vec::new();
    let mut beams = Vec::new();
    let mut nodes = Vec::new();
    let height = if contact.is_some() { 384 } else { 64 };
    let mut base = RgbaImage::new(128, height);
    let mut light = RgbaImage::new(128, height);
    let mut used = BTreeSet::new();
    for (index, &[a, b, c]) in faces.iter().enumerate() {
        for (p, q) in [(a, b), (b, c), (c, a)] {
            edges.insert((p.min(q), p.max(q)));
        }
        if glass == 0. {
            continue;
        }
        let m = midpoint(points[a], points[b]);
        let axis = offset(points[b], points[a], -1.);
        let up = offset(points[c], m, -1.);
        let w = length(axis);
        let h = length(up);
        let th = 48. * h / w;
        let tile = if th < 39. { 1 } else { 51 };
        if used.insert(tile) {
            panel_map(&mut base, &mut light, tile, th, color, glass);
        }
        let side = json!({"uv":[tile,1],"uv_size":[48.,th]});
        panels.push(section(
            format!("panel_{index}"),
            center,
            midpoint(m, points[c]),
            [w, h, radius * 0.0001],
            orientation(unit(axis), unit(up)),
            json!({"north":side,"south":side}),
        ));
    }
    for (tile, tint, gain) in [(1, color, 0.18), (17, accent, 0.35)] {
        for y in 47..61 {
            for x in tile - 1..tile + 13 {
                if let Some(ink) = frame {
                    base.put_pixel(x, y, ink);
                    continue;
                }
                let shade = if tile == 1 {
                    0.5
                } else if (21..25).contains(&x) && (52..56).contains(&y) {
                    0.94
                } else {
                    0.62
                };
                base.put_pixel(x, y, radiance(tint, shade));
                light.put_pixel(x, y, radiance(tint, gain * shade * 1.6));
            }
        }
    }
    for (index, &(a, b)) in edges.iter().enumerate() {
        let m = midpoint(points[a], points[b]);
        let axis = offset(points[b], points[a], -1.);
        let size = [length(axis), width, width];
        beams.push(section(
            format!("edge_{index}"),
            center,
            m,
            size,
            orientation(unit(axis), unit(m)),
            box_uv(size, 1),
        ));
    }
    for (index, &p) in points.iter().enumerate() {
        let size = [width * 1.72; 3];
        nodes.push(section(
            format!("node_{index}"),
            center,
            p,
            size,
            [0.; 3],
            box_uv(size, 17),
        ));
    }
    let reach = if contact.is_some() {
        (width * 2.).max(radius * 0.20)
    } else {
        width * 2.
    };
    let bounds = (radius + reach) / 8.;
    let mut model = json!({"format_version":"1.12.0","minecraft:geometry":[{
        "description":{"identifier":"geometry.geodesic_shell","texture_width":128,"texture_height":height,
            "visible_bounds_width":bounds, "visible_bounds_height":bounds, "visible_bounds_offset":center.map(|v| v/16.)},
        "bones":[{"name":"shield","pivot":center},
            {"name":"shield_edges","parent":"shield","pivot":center,"cubes":beams},
            {"name":"shield_nodes","parent":"shield","pivot":center,"cubes":nodes},
            {"name":"shield_glass","parent":"shield","pivot":center,"cubes":panels}]
    }]});
    if tilt > 0. {
        let bones = model["minecraft:geometry"][0]["bones"]
            .as_array_mut()
            .unwrap();
        for child in bones.iter_mut().skip(1) {
            child["parent"] = json!("shield_rotor");
        }
        bones.insert(
            1,
            json!({"name":"shield_rotor","parent":"shield","pivot":center}),
        );
    }
    if let Some(angle) = contact {
        let tint = args["contact_color"]
            .as_str()
            .map(texture::color)
            .transpose()?
            .unwrap_or(color);
        ensure!(tint[3] == 255, "Use an opaque contact color");
        model["minecraft:geometry"][0]["bones"]
            .as_array_mut()
            .unwrap()
            .push(contact_patch(
                center, radius, angle, &mut base, &mut light, tint, accent,
            ));
    }
    let preview = RgbaImage::from_fn(128, height, |x, y| {
        composite(*base.get_pixel(x, y), *light.get_pixel(x, y))
    });
    let audit = blockbench_mcp::audit_bitmap(&model, &base)?;
    let emission = blockbench_mcp::audit_bitmap(&model, &light)?;
    for check in [&audit, &emission] {
        ensure!(
            check["degenerate"] == 0
                && check["out_of_bounds"] == 0
                && check["stretched"] == 0
                && check["different_edges"] == 0,
            "Invalid shell UV"
        );
    }
    let mut files = vec![
        ("model.geo.json".into(), json_bytes(&model)?),
        ("base.png".into(), texture::encode(&base)?),
        ("emission.png".into(), texture::encode(&light)?),
        ("texture.png".into(), texture::encode(&preview)?),
    ];
    if let Some(period) = spin {
        files.push((
            "model.animation.json".into(),
            json_bytes(&spin_clip(period, tilt))?,
        ));
    }
    let mut result = app.folder(text(args, "out")?, files)?;
    result["report"] = audit;
    result["emission_report"] = emission;
    result["triangles"] = json!(faces.len());
    result["struts"] = json!(edges.len());
    result["nodes"] = json!(points.len());
    Ok(result)
}

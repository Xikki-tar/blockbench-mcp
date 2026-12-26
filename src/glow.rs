use crate::{
    App,
    storage::{json_bytes, text},
    texture::{self, Pixel},
};
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};
use std::f64::consts::TAU;

type Point = [f64; 3];
type Tile = [u32; 4];

const FACES: [[&str; 2]; 3] = [["west", "east"], ["down", "up"], ["north", "south"]];
const UV_AXES: [[usize; 2]; 3] = [[2, 1], [0, 2], [0, 1]];
const HEART: Tile = [0, 0, 48, 48];
const JOINT: Tile = [48, 0, 16, 16];
const STAR: Tile = [64, 0, 24, 24];
const STRIP: Tile = [48, 24, 40, 12];
const MIST: Tile = [0, 48, 48, 48];
const SEAL: Tile = [48, 48, 48, 48];
const LIGHT: Tile = [48, 16, 4, 4];
const WARM: Tile = [52, 16, 4, 4];
const COOL: Tile = [56, 16, 4, 4];
const DUST: Tile = [60, 16, 4, 4];

struct Atlas {
    base: RgbaImage,
    emission: RgbaImage,
    preview: RgbaImage,
    offset: u32,
}

struct Rig {
    root: String,
    center: Point,
    radius: f64,
    period: f64,
    offset: u32,
    bones: Vec<Value>,
    motion: Value,
    idle: Value,
}

fn number(n: f64) -> f64 {
    (n * 1e6).round() / 1e6
}

fn point(value: &Value) -> Result<Point> {
    let p: Point = serde_json::from_value(value.clone()).context("Expected XYZ coordinates")?;
    ensure!(p.iter().all(|n| n.abs() <= 65536.), "Invalid coordinates");
    Ok(p)
}

fn mix(a: Pixel, b: Pixel, t: f64) -> Pixel {
    let v = t.clamp(0., 1.);
    Rgba(std::array::from_fn(|i| {
        (f64::from(a[i]) * (1. - v) + f64::from(b[i]) * v).round() as u8
    }))
}

fn radiance(color: Pixel, strength: f64) -> Pixel {
    let mut p = Rgba([0, 0, 0, 0]);
    for i in 0..3 {
        p[i] = (f64::from(color[i]) * strength * f64::from(color[3]) / 255.).round() as u8;
    }
    if p[0] | p[1] | p[2] != 0 {
        p[3] = 255;
    }
    p
}

fn composite(base: Pixel, light: Pixel) -> Pixel {
    if base[3] > 0 {
        return Rgba([
            base[0].saturating_add(light[0]),
            base[1].saturating_add(light[1]),
            base[2].saturating_add(light[2]),
            base[3],
        ]);
    }
    let peak = light[0].max(light[1]).max(light[2]);
    if peak < 7 {
        return Rgba([0; 4]);
    }
    let alpha = (f64::from(peak) * (0.53 + 0.47 * f64::from(peak) / 255.)).round() as u8;
    let mut p = Rgba([0, 0, 0, alpha]);
    for i in 0..3 {
        p[i] = (u16::from(light[i]) * 255 / u16::from(peak)) as u8;
    }
    p
}

fn shape(tile: Tile, x: f64, y: f64) -> (f64, f64) {
    let d = x.hypot(y);
    let wave = |width: f64| (-(d / width).powi(2)).exp();
    let falloff = ((1. - d) * 5.).clamp(0., 1.);
    let cross =
        |width: f64| (-(x.abs().min(y.abs()) / width).powi(2)).exp() * (1. - d).max(0.).powi(3);
    match tile {
        HEART => (
            (0.44 * wave(0.35) + 0.8 * wave(0.14) + 1.2 * cross(0.04)) * falloff,
            0.85 * wave(0.31),
        ),
        JOINT => (0.38 * wave(0.54) * falloff, 0.18 * wave(0.25)),
        STAR => (
            (0.75 * wave(0.28) + 2.2 * cross(0.064)) * falloff,
            0.95 * wave(0.31),
        ),
        STRIP => (
            0.34 * (-(y / 0.55).powi(2)).exp()
                * ((1. - x.abs()) * 6.).min(1.)
                * ((1. - y.abs()) * 5.).min(1.),
            0.04,
        ),
        MIST => (0.095 * wave(0.58) * falloff, 0.),
        SEAL => {
            let angle = y.atan2(x) / TAU;
            let tick = (angle * 16.).rem_euclid(1.);
            let arc = (angle * 4.).rem_euclid(1.);
            let facet = x.abs().min(y.abs()) + (x.abs().max(y.abs()) - 0.69).abs();
            let ring = if facet < 0.078 {
                0.88
            } else if (0.66..0.718).contains(&d) && (0.12..0.88).contains(&arc) {
                0.53
            } else if (0.81..0.88).contains(&d) && !(0.12..0.88).contains(&tick) {
                0.58
            } else if (0.51..0.56).contains(&d) && (0.33..0.67).contains(&arc) {
                0.36
            } else {
                0.
            };
            (
                (ring + 0.15 * (-((d - 0.69) / 0.14).powi(2)).exp() + 0.13 * wave(0.72)) * falloff,
                ring * 0.77,
            )
        }
        LIGHT => (0.96, 1.),
        WARM => (0.87, 0.35),
        COOL => (0.84, 0.05),
        DUST => (0.49, 0.17),
        _ => (0., 0.),
    }
}

impl Atlas {
    fn new(
        source: &RgbaImage,
        mask: Option<&RgbaImage>,
        color: Pixel,
        accent: Pixel,
        gain: f64,
    ) -> Result<Self> {
        let (w, h) = source.dimensions();
        ensure!(w <= texture::EDGE - 96, "No room for the glow atlas");
        ensure!(
            mask.is_none_or(|m| m.dimensions() == (w, h)),
            "Mask and texture sizes differ"
        );
        let width = (w + 96).next_power_of_two();
        let height = h.max(96).next_power_of_two();
        let mut base = RgbaImage::new(width, height);
        image::imageops::replace(&mut base, source, 0, 0);
        let mut emission = RgbaImage::new(width, height);
        for (x, y, p) in source.enumerate_pixels() {
            let light = if let Some(mask) = mask {
                *mask.get_pixel(x, y)
            } else {
                let high = f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2]);
                radiance(*p, ((high - 236.) / 460.).clamp(0., 1.) * 0.72)
            };
            emission.put_pixel(x, y, radiance(light, gain));
        }
        for tile in [
            HEART, JOINT, STAR, STRIP, MIST, SEAL, LIGHT, WARM, COOL, DUST,
        ] {
            let [u, v, s, t] = tile;
            for x in 0..s {
                for y in 0..t {
                    let (strength, blend) = shape(
                        tile,
                        (2. * f64::from(x) + 1.) / f64::from(s) - 1.,
                        (2. * f64::from(y) + 1.) / f64::from(t) - 1.,
                    );
                    let hue = match tile {
                        LIGHT => mix(accent, Rgba([255; 4]), 0.82),
                        COOL => accent,
                        _ => mix(color, accent, blend),
                    };
                    let pos = [w + u + x, v + y];
                    emission.put_pixel(pos[0], pos[1], radiance(hue, strength * gain));
                    if matches!(tile, LIGHT | WARM | COOL | DUST) {
                        base.put_pixel(
                            pos[0],
                            pos[1],
                            radiance(hue, if tile == LIGHT { 0.78 } else { 0.51 }),
                        );
                    }
                }
            }
        }
        let preview = RgbaImage::from_fn(width, height, |x, y| {
            composite(*base.get_pixel(x, y), *emission.get_pixel(x, y))
        });
        Ok(Self {
            base,
            emission,
            preview,
            offset: w,
        })
    }
}

fn piece(center: Point, size: Point, axis: Option<usize>, tile: Tile, offset: u32) -> Value {
    let [u, v, w, h] = tile;
    let origin: Point = std::array::from_fn(|i| number(center[i] - size[i] * 0.5));
    let mut faces = json!({});
    for (i, pair) in FACES.iter().enumerate() {
        if axis.is_some_and(|a| i != a) {
            continue;
        }
        let [a, b] = UV_AXES[i];
        let mut face = json!({"uv":[u+offset,v],"uv_size":[w,h]});
        if w > h && size[a] < size[b] {
            face["uv_rotation"] = json!(90);
        }
        for name in pair {
            faces[name] = face.clone();
        }
    }
    json!({"origin":origin,"size":size.map(number),"uv":faces})
}

fn sprite(parts: &mut Vec<Value>, center: Point, diameter: f64, tile: Tile, offset: u32) {
    for axis in 0..3 {
        let mut size = [diameter; 3];
        size[axis] = 0.002;
        parts.push(piece(center, size, Some(axis), tile, offset));
    }
}

fn illuminate(bone: &mut Value, offset: u32, pivot: Point) -> Result<usize> {
    let Some(cubes) = bone.get_mut("cubes").and_then(Value::as_array_mut) else {
        return Ok(0);
    };
    let mut extra = vec![];
    for cube in cubes.iter() {
        let size = point(&cube["size"])?;
        let origin = point(&cube["origin"])?;
        let center: Point = std::array::from_fn(|i| origin[i] + size[i] * 0.5);
        if center
            .iter()
            .zip(pivot)
            .all(|(a, b)| (a - b).abs() < 0.0001)
        {
            continue;
        }
        if cube
            .get("rotation")
            .map(point)
            .transpose()?
            .is_some_and(|v| v != [0.; 3])
        {
            continue;
        }
        let mut axes = [0, 1, 2];
        axes.sort_by(|a, b| size[*a].total_cmp(&size[*b]));
        let [a, b, c] = axes;
        if size[a] < 0.001 || (size[a] - size[b]).abs() > 0.0001 {
            continue;
        }
        if (size[c] - size[a]).abs() < 0.0001 {
            sprite(&mut extra, center, size[a] * 2.95, JOINT, offset);
        } else if (6.0..=14.0).contains(&(size[c] / size[a])) {
            for axis in [a, b] {
                let mut strip = [size[c] * 0.3; 3];
                strip[c] = size[c];
                strip[axis] = 0.002;
                extra.push(piece(center, strip, Some(axis), STRIP, offset));
            }
        }
    }
    let count = extra.len();
    cubes.extend(extra);
    Ok(count)
}

fn key(track: &mut Value, channel: &str, period: f64, phase: f64, value: Point) {
    let width = period.floor().to_string().len() + 7;
    let time = format!("{:0width$.6}", period * phase);
    track[channel][time] = json!({"vector":value.map(number)});
}

impl Rig {
    fn add(
        &mut self,
        name: &str,
        center: Point,
        cubes: Vec<Value>,
        track: Value,
        rest: f64,
        attached: bool,
    ) {
        let mut bone = json!({"name":name,"pivot":center,"cubes":cubes});
        if attached {
            bone["parent"] = json!(self.root);
        }
        self.bones.push(bone);
        let mut idle = json!({});
        for channel in ["rotation", "position", "scale"] {
            if let Some(first) = track[channel].as_object().and_then(|v| v.values().next()) {
                idle[channel]["0.0"] = first.clone();
            }
        }
        idle["scale"]["0.0"] = json!({"vector":[rest,rest,rest]});
        self.motion[name] = track;
        self.idle[name] = idle;
    }

    fn heart(&mut self) {
        let mut parts = vec![];
        sprite(
            &mut parts,
            self.center,
            self.radius * 2.7,
            HEART,
            self.offset,
        );
        sprite(
            &mut parts,
            self.center,
            self.radius * 3.94,
            MIST,
            self.offset,
        );
        let mut track = json!({});
        for i in 0..=48 {
            let t = i as f64 / 48.;
            let s = 1. + 0.102 * (4. * TAU * t).sin() + 0.038 * (8. * TAU * t).sin();
            key(&mut track, "scale", self.period, t, [s; 3]);
        }
        for i in 0..=4 {
            let t = i as f64 / 4.;
            key(&mut track, "rotation", self.period, t, [0., -360. * t, 0.]);
        }
        self.add("glow_heart", self.center, parts, track, 0.65, true);
    }

    fn spark(&mut self, index: usize, count: usize, inner: bool) {
        let start = TAU * index as f64 / count as f64;
        let tilt: f64 = if inner {
            0.78
        } else {
            [0.43, -0.57, 0.64, -0.29][index % 4]
        };
        let twist = if inner {
            0.6
        } else {
            0.4 + 1.94 * (index % 3) as f64
        };
        let turns = if inner {
            -2.
        } else if index.is_multiple_of(3) {
            -1.
        } else {
            1.
        };
        let distance = self.radius
            * if inner {
                0.56
            } else {
                1.90 + (index % 3) as f64 * 0.17
            };
        let main = !inner && index.is_multiple_of(2);
        let size = self.radius
            * if inner {
                0.068
            } else if main {
                0.124
            } else {
                0.086
            };
        let tint = if inner {
            COOL
        } else if main {
            LIGHT
        } else {
            WARM
        };
        let orbit = if inner { "inner" } else { "outer" };
        let length = if main { 3 } else { 1 };
        for j in 0..length {
            let tile = if j == 0 {
                tint
            } else if j == 1 {
                WARM
            } else {
                DUST
            };
            let mut pieces = vec![piece(
                self.center,
                [size * [1., 0.67, 0.46][j]; 3],
                None,
                tile,
                self.offset,
            )];
            if j == 0 {
                sprite(
                    &mut pieces,
                    self.center,
                    size * if main { 7.2 } else { 4.9 },
                    if main { STAR } else { JOINT },
                    self.offset,
                );
            }
            let mut track = json!({});
            for i in 0..=64 {
                let t = i as f64 / 64.;
                let theta = TAU * t * turns + start - turns.signum() * j as f64 * 0.09;
                let r = distance * (1. + 0.065 * (theta * 2. + start).sin());
                let (s, c) = theta.sin_cos();
                let (a, b) = twist.sin_cos();
                let d = s * tilt.cos();
                let pos = [
                    -r * (c * b - d * a),
                    r * s * tilt.sin(),
                    r * (d * b + c * a),
                ];
                let pulse = 0.81
                    + 0.20 * (TAU * t * 3. + start).cos()
                    + 0.11 * (TAU * t * 5. + twist).sin();
                key(&mut track, "position", self.period, t, pos);
                key(&mut track, "scale", self.period, t, [pulse; 3]);
            }
            for i in 0..=8 {
                let t = i as f64 / 8.;
                key(
                    &mut track,
                    "rotation",
                    self.period,
                    t,
                    [0., 360. * turns * t, 45.],
                );
            }
            self.add(
                &format!("glow_{orbit}_{index}_{j}"),
                self.center,
                pieces,
                track,
                0.001,
                true,
            );
        }
    }

    fn platform(&mut self, y: f64) {
        let center = [self.center[0], y, self.center[2]];
        let size = self.radius * 7.;
        let pad = piece(center, [size, 0.002, size], Some(1), SEAL, self.offset);
        let mut track = json!({});
        for i in 0..=16 {
            let t = i as f64 / 16.;
            key(&mut track, "rotation", self.period, t, [0., 360. * t, 0.]);
            key(
                &mut track,
                "scale",
                self.period,
                t,
                [0.95 + 0.045 * (2. * TAU * t).sin(); 3],
            );
        }
        self.add("glow_pad", center, vec![pad], track, 0.001, false);
    }
}

fn append(clips: &mut Value, name: &str, tracks: Value) -> Result<()> {
    let dst = clips["animations"]
        .get_mut(name)
        .and_then(|clip| clip.get_mut("bones"))
        .and_then(Value::as_object_mut)
        .context("Clip must contain a bones object")?;
    for (bone, keys) in tracks.as_object().context("Missing generated tracks")? {
        ensure!(!dst.contains_key(bone), "Glow animation already exists");
        dst.insert(bone.clone(), keys.clone());
    }
    Ok(())
}

impl App {
    pub fn glow_rig(&self, args: &Value) -> Result<Value> {
        let mut model = self.read_json(text(args, "source")?)?;
        let mut clips = self.read_json(text(args, "animations")?)?;
        let root = text(args, "bone")?;
        let animation = text(args, "animation")?;
        let period = clips["animations"][animation]["animation_length"]
            .as_f64()
            .context("Supply an existing timed animation")?;
        let radius = args["radius"].as_f64().context("Missing radius")?;
        let count = args["sparks"].as_u64().unwrap_or(8);
        let gain = args["gain"].as_f64().unwrap_or(1.);
        ensure!(
            (0.05..=128.).contains(&radius)
                && (0.25..=120.).contains(&period)
                && count <= 16
                && (0.05..=2.).contains(&gain),
            "Use radius 0.05..128, period 0.25..120, sparks 0..16, gain 0.05..2"
        );
        let source = texture::decode(&self.read(text(args, "texture")?, &["png"])?)?;
        let mask = if let Some(path) = args["mask"].as_str() {
            Some(texture::decode(&self.read(path, &["png"])?)?)
        } else {
            None
        };
        let color = texture::color(args["color"].as_str().unwrap_or("922bff"))?;
        let accent = texture::color(args["accent"].as_str().unwrap_or("76eaff"))?;
        ensure!(
            color[3] == 255 && accent[3] == 255,
            "Use opaque palette colors"
        );
        let input = crate::uv::audit_bitmap(&model, &source)?;
        ensure!(
            input["out_of_bounds"] == 0 && input["degenerate"] == 0,
            "Invalid source UVs"
        );
        let geo = model["minecraft:geometry"]
            .as_array_mut()
            .and_then(|g| g.first_mut())
            .context("Expected GeckoLib model")?;
        ensure!(
            geo["description"]["texture_width"].as_f64() == Some(source.width() as f64)
                && geo["description"]["texture_height"].as_f64() == Some(source.height() as f64),
            "Use one pixel per UV unit"
        );
        let bones = geo["bones"]
            .as_array_mut()
            .context("Expected bones array")?;
        let mut names = std::collections::BTreeSet::new();
        for b in bones.iter() {
            let name = text(b, "name")?;
            ensure!(
                !name.starts_with("glow_") && names.insert(name.to_owned()),
                "Duplicate or reserved glow_ bone"
            );
        }
        let parent = bones
            .iter()
            .find(|b| b["name"] == root)
            .context("Unknown light anchor")?;
        let center = point(&parent["pivot"])?;
        let atlas = Atlas::new(&source, mask.as_ref(), color, accent, gain)?;
        let mut rig = Rig {
            root: root.to_owned(),
            center,
            radius,
            period,
            offset: atlas.offset,
            bones: vec![],
            motion: json!({}),
            idle: json!({}),
        };
        let mut extra = 0;
        if args["edges"] == true {
            let mut selected = std::collections::BTreeSet::from([root.to_owned()]);
            loop {
                let n = selected.len();
                for b in bones.iter() {
                    if b["parent"].as_str().is_some_and(|p| selected.contains(p)) {
                        selected.insert(text(b, "name")?.to_owned());
                    }
                }
                if selected.len() == n {
                    break;
                }
            }
            for bone in bones.iter_mut() {
                if selected.contains(text(bone, "name")?) {
                    extra += illuminate(bone, atlas.offset, center)?;
                    ensure!(extra <= 1500, "Too many glow surfaces");
                }
            }
        }
        rig.heart();
        for i in 0..count {
            rig.spark(i as usize, count as usize, false);
        }
        if count > 0 {
            for i in 0..3 {
                rig.spark(i, 3, true);
            }
        }
        if let Some(y) = args["pad_y"].as_f64() {
            ensure!(y.abs() < 65536., "Invalid platform height");
            rig.platform(y);
        }
        let added = rig.bones.len();
        bones.extend(rig.bones);
        geo["description"]["texture_width"] = json!(atlas.base.width());
        geo["description"]["texture_height"] = json!(atlas.base.height());
        append(&mut clips, animation, rig.motion)?;
        if let Some(rest) = args["rest"].as_str() {
            ensure!(rest != animation, "Use a separate rest clip");
            append(&mut clips, rest, rig.idle)?;
        }
        let audit = crate::uv::audit_bitmap(&model, &atlas.base)?;
        let light_audit = crate::uv::audit_bitmap(&model, &atlas.emission)?;
        ensure!(
            audit["out_of_bounds"] == 0
                && audit["degenerate"] == 0
                && audit["stretched"] == input["stretched"],
            "Invalid effect UVs"
        );
        let mut report = self.folder(
            text(args, "out")?,
            vec![
                ("model.geo.json".into(), json_bytes(&model)?),
                ("model.animation.json".into(), json_bytes(&clips)?),
                ("base.png".into(), texture::encode(&atlas.base)?),
                ("emission.png".into(), texture::encode(&atlas.emission)?),
                ("texture.png".into(), texture::encode(&atlas.preview)?),
            ],
        )?;
        report["report"] = audit;
        report["emission_report"] = light_audit;
        report["added_bones"] = json!(added);
        report["edge_planes"] = json!(extra);
        report["period"] = json!(period);
        Ok(report)
    }
}

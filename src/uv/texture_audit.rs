use super::{Face, Point, parse, pixels, span};
use crate::{
    App,
    storage::{model_format, text},
    texture,
};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Bounds = [u32; 4];

const CLEAR: u8 = 1;
const SOLID: u8 = 2;
const PARTIAL: u8 = 4;
const LIT: u8 = 8;
const CLIPPED: u8 = 16;
const CHANGED: u8 = 32;

#[derive(Default)]
struct Changes {
    count: usize,
    bounds: Option<Bounds>,
}

impl Changes {
    fn include(&mut self, x: u32, y: u32) {
        self.count += 1;
        let [left, top, right, bottom] = self.bounds.get_or_insert([x, y, x + 1, y + 1]);
        *left = (*left).min(x);
        *top = (*top).min(y);
        *right = (*right).max(x + 1);
        *bottom = (*bottom).max(y + 1);
    }
}

#[derive(Default)]
struct Region {
    uses: usize,
    flags: u8,
    clipped: usize,
    changes: Changes,
}

impl Region {
    fn mode(&self) -> &'static str {
        match self.flags & (CLEAR | SOLID | PARTIAL) {
            SOLID => "opaque",
            CLEAR if self.flags & LIT != 0 => "emission_only",
            CLEAR => "empty",
            bits if bits & PARTIAL != 0 => "translucent",
            _ => "cutout",
        }
    }
}

struct Mapping<'a> {
    face: &'a Face,
    rect: Bounds,
    density: Point,
}

struct ProjectPart {
    name: String,
    bone: String,
    index: usize,
    box_uv: bool,
}

enum Labels {
    Exported(Value),
    Project {
        parts: BTreeMap<String, ProjectPart>,
        groups: BTreeMap<String, String>,
    },
}

struct AuditModel {
    format: &'static str,
    sheet: Point,
    cubes: Vec<Vec<Face>>,
    labels: Labels,
    embedded: Option<String>,
}

fn group_paths(doc: &Value) -> Result<BTreeMap<String, String>> {
    let mut declared = BTreeMap::new();
    for (i, group) in doc["groups"].as_array().into_iter().flatten().enumerate() {
        ensure!(i < 8192, "Too many project groups");
        declared.insert(text(group, "uuid")?, (i, group));
    }
    let mut groups = BTreeMap::new();
    let mut pending = vec![("/outliner".to_owned(), &doc["outliner"])];
    let mut count = 0;
    while let Some((path, list)) = pending.pop() {
        for (i, node) in list.as_array().into_iter().flatten().enumerate() {
            if !node.is_object() {
                continue;
            }
            count += 1;
            ensure!(count <= 8192, "Too many project groups");
            let here = format!("{path}/{i}");
            let (source, group) = match declared.get(text(node, "uuid")?) {
                Some((id, group)) => (format!("/groups/{id}"), *group),
                None => (here.clone(), node),
            };
            let name = text(group, "name")?;
            ensure!(name.len() <= 1024, "Name exceeds 1024 bytes");
            groups.insert(name.to_owned(), source);
            if node["children"].is_array() {
                pending.push((format!("{here}/children"), &node["children"]));
            }
        }
    }
    Ok(groups)
}

fn read_model(app: &App, args: &Value) -> Result<AuditModel> {
    let mut model = app.read_geometry(text(args, "source")?)?;
    let format = model_format(&model)?;
    if format != "bbmodel" {
        let parsed = parse(&mut model)?;
        return Ok(AuditModel {
            format,
            sheet: parsed.sheet,
            cubes: parsed.cubes,
            labels: Labels::Exported(model),
            embedded: None,
        });
    }
    let groups = group_paths(&model)?;
    let scene = app.scene_from(args, model)?;
    let sheet = scene.resolution()?;
    let mut parts = BTreeMap::new();
    let mut cubes = Vec::with_capacity(scene.cubes.len());
    for cube in scene.cubes {
        parts.insert(
            cube.path,
            ProjectPart {
                name: cube.name,
                bone: cube.bone,
                index: cube.index,
                box_uv: cube.box_uv,
            },
        );
        cubes.push(cube.panels);
    }
    ensure!(
        cubes.iter().any(|c| !c.is_empty()),
        "No visible textured faces in project"
    );
    Ok(AuditModel {
        format,
        sheet,
        cubes,
        labels: Labels::Project { parts, groups },
        embedded: scene.embedded,
    })
}

fn mapping(face: &Face, scale: Point, size: [u32; 2]) -> Result<Mapping<'_>, &'static str> {
    let uv = pixels(face, scale);
    if uv.iter().any(|point| {
        (0..2).any(|axis| !(-1e-7..=f64::from(size[axis]) + 1e-7).contains(&point[axis]))
    }) {
        return Err("out_of_bounds");
    }
    let sides = [span(uv[0], uv[3]), span(uv[0], uv[1])];
    if sides[0] * sides[1] < 1e-10 || face.size[0] * face.size[1] < 1e-10 {
        return Err("degenerate");
    }
    let mut rect = [0; 4];
    for axis in 0..2 {
        let a = uv[0][axis];
        let b = uv[2][axis];
        let lo = (a.min(b) + 1e-8).floor() as u32;
        let hi = (a.max(b) - 1e-8).ceil() as u32;
        rect[axis] = lo.min(size[axis] - 1);
        rect[axis + 2] = hi.clamp(rect[axis] + 1, size[axis]);
    }
    Ok(Mapping {
        face,
        rect,
        density: [sides[0] / face.size[0], sides[1] / face.size[1]],
    })
}

fn owner<'a>(labels: &'a Labels, face: &'a Face) -> Option<(&'a str, &'a str)> {
    match labels {
        Labels::Exported(model) => {
            let (path, _) = face.location.split_once("/cubes/")?;
            let name = model
                .pointer(path)?
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Some((path, name))
        }
        Labels::Project { parts, groups } => {
            let (path, _) = face.location.split_once("/faces/")?;
            let name = &parts.get(path)?.bone;
            Some((groups.get(name)?, name))
        }
    }
}

fn address(labels: &Labels, face: &Face) -> Value {
    let mut entry = json!({"face":face.location});
    if let Some((_, name)) = owner(labels, face)
        && !name.is_empty()
    {
        entry["bone"] = json!(name.chars().take(128).collect::<String>());
    }
    match labels {
        Labels::Exported(model) => {
            for (field, split) in [("cube", "/uv/"), ("element", "/faces/")] {
                if let Some((path, _)) = face.location.split_once(split)
                    && let Some(name) = model.pointer(path).and_then(|v| v["name"].as_str())
                {
                    entry[field] = json!(name.chars().take(128).collect::<String>());
                }
            }
        }
        Labels::Project { parts, .. } => {
            if let Some((path, _)) = face.location.split_once("/faces/")
                && let Some(part) = parts.get(path)
            {
                entry["cube"] = json!(part.name.chars().take(128).collect::<String>());
                entry["cube_path"] = json!(path);
                entry["index"] = json!(part.index);
                entry["box_uv"] = json!(part.box_uv);
                entry["uv_source"] = json!(if part.box_uv {
                    format!("{path}/uv_offset")
                } else {
                    format!("{}/uv", face.location)
                });
            }
        }
    }
    entry
}

fn cover(regions: &BTreeMap<Bounds, Region>, [width, height]: [u32; 2]) -> Result<Vec<u8>> {
    let total: u64 = regions
        .keys()
        .map(|[x, y, right, bottom]| u64::from((right - x) * (bottom - y)))
        .sum();
    ensure!(
        total <= 32_000_000,
        "Texture audit exceeds 32 million pixels in distinct UV rectangles"
    );
    let mut mask = vec![0_u8; (width * height) as usize];
    for (&[x, y, right, bottom], region) in regions {
        for row in y..bottom {
            let start = (row * width + x) as usize;
            let end = (row * width + right) as usize;
            for count in &mut mask[start..end] {
                *count = if *count == 0 && region.uses == 1 {
                    1
                } else {
                    2
                };
            }
        }
    }
    Ok(mask)
}

fn scan(
    mask: &mut [u8],
    base: &RgbaImage,
    emission: Option<&RgbaImage>,
    reference: Option<&RgbaImage>,
    gain: f64,
) -> Value {
    let (mut used, mut shared) = (0, 0);
    let (mut opaque, mut partial, mut lit, mut only_light) = (0, 0, 0, 0);
    let (mut clipped, mut white, mut channels) = (0, 0, [0; 3]);
    let (mut rgb, mut alpha, mut shared_changes) = (0, 0, 0);
    let mut changes = Changes::default();
    let mut unused = Changes::default();
    for ((x, y, pixel), mark) in base.enumerate_pixels().zip(mask) {
        let coverage = *mark;
        *mark = 0;
        if let Some(old) = reference.map(|img| img.get_pixel(x, y))
            && pixel != old
        {
            *mark |= CHANGED;
            rgb += i32::from(pixel.0[..3] != old.0[..3]);
            alpha += i32::from(pixel[3] != old[3]);
            if coverage == 0 {
                unused.include(x, y);
            } else {
                changes.include(x, y);
                shared_changes += i32::from(coverage == 2);
            }
        }
        if coverage == 0 {
            continue;
        }
        used += 1;
        shared += i32::from(coverage == 2);
        *mark |= match pixel[3] {
            0 => CLEAR,
            255 => {
                opaque += 1;
                SOLID
            }
            _ => {
                partial += 1;
                PARTIAL
            }
        };
        let Some(light) = emission.map(|img| img.get_pixel(x, y)) else {
            continue;
        };
        if light[3] == 0 || light[0] | light[1] | light[2] == 0 {
            continue;
        }
        *mark |= LIT;
        lit += 1;
        only_light += i32::from(pixel[3] == 0);
        let mut saturated = true;
        for i in 0..3 {
            let dark = (u16::from(pixel[i]) * u16::from(pixel[3]) + 127) / 255;
            let glow = (f64::from(light[i]) * f64::from(light[3]) * gain / 255.).round() as u16;
            let level = dark + glow;
            saturated &= level >= 255;
            if level > 255 {
                channels[i] += 1;
                *mark |= CLIPPED;
            }
        }
        if *mark & CLIPPED != 0 {
            clipped += 1;
            white += i32::from(saturated);
        }
    }
    json!({
        "used_pixels":used,"shared_pixels":shared,
        "alpha":{"opaque_pixels":opaque,"partial_pixels":partial,"transparent_pixels":used-opaque-partial},
        "emission":emission.map(|_| json!({
            "gain":gain,"lit_pixels":lit,"emission_only_pixels":only_light,
            "clipped_pixels":clipped,"clipped_channels":channels,"clipped_white_pixels":white
        })),
        "changes":reference.map(|_| json!({
            "pixels":changes.count+unused.count,"rgb_pixels":rgb,"alpha_pixels":alpha,
            "used_pixels":changes.count,"shared_pixels":shared_changes,"unused_pixels":unused.count,
            "used_bounds":changes.bounds,"unused_bounds":unused.bounds
        }))
    })
}

fn inspect(regions: &mut BTreeMap<Bounds, Region>, mask: &[u8], width: u32) {
    for (&[x, y, right, bottom], region) in regions {
        for row in y..bottom {
            for col in x..right {
                let flags = mask[(row * width + col) as usize];
                region.flags |= flags;
                region.clipped += usize::from(flags & CLIPPED != 0);
                if flags & CHANGED != 0 {
                    region.changes.include(col, row);
                }
            }
        }
    }
}

fn sample_face(model: &Labels, mapping: &Mapping<'_>, region: &Region) -> Value {
    let mut sample = address(model, mapping.face);
    sample["rect"] = json!(mapping.rect);
    sample["mode"] = json!(region.mode());
    sample["same_rect_faces"] = json!(region.uses);
    sample["density"] = json!(mapping.density);
    if region.clipped > 0 {
        sample["clipped_pixels"] = json!(region.clipped);
    }
    if region.changes.count > 0 {
        sample["changed_pixels"] = json!(region.changes.count);
        sample["changed_bounds"] = json!(region.changes.bounds);
    }
    sample
}

fn examples<K>(
    model: &Labels,
    regions: &BTreeMap<Bounds, Region>,
    ranked: &[(K, &Mapping<'_>)],
    limit: usize,
) -> Value {
    let mut seen = BTreeSet::new();
    let mut first = Vec::new();
    let mut repeated = Vec::new();
    for (_, mapped) in ranked {
        if seen.insert(mapped.rect) {
            first.push(mapped);
            if first.len() == limit {
                break;
            }
        } else if repeated.len() < limit {
            repeated.push(mapped);
        }
    }
    Value::Array(
        first
            .into_iter()
            .chain(repeated)
            .take(limit)
            .map(|m| sample_face(model, m, &regions[&m.rect]))
            .collect(),
    )
}

fn median(faces: &[Mapping<'_>]) -> Option<f64> {
    let mut values: Vec<_> = faces
        .iter()
        .map(|m| (m.density[0] * m.density[1]).sqrt())
        .collect();
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    (n > 0).then(|| (values[(n - 1) / 2] + values[n / 2]) * 0.5)
}

impl App {
    pub(crate) fn texture_audit(&self, args: &Value) -> Result<Value> {
        let limit = args["limit"].as_u64().unwrap_or(20);
        ensure!((1..=100).contains(&limit), "Use limit 1..100");
        let limit = limit as usize;
        let target = args["density"].as_f64();
        let tolerance = args["tolerance"].as_f64().unwrap_or(0.1);
        let gain = args["gain"].as_f64().unwrap_or(1.);
        ensure!(
            target.is_none_or(|n| n > 0. && n <= 65536.),
            "Use density >0 and <=65536"
        );
        ensure!((0.0..=1.0).contains(&tolerance), "Use tolerance 0..1");
        ensure!((0.0..=2.0).contains(&gain), "Use gain 0..2");
        let parsed = read_model(self, args)?;
        let model = parsed.labels;
        let image = |key: &str| texture::decode(&self.read(text(args, key)?, &["png"])?);
        let base = if args.get("texture").is_some() {
            image("texture")?
        } else {
            let png = parsed
                .embedded
                .context("Supply texture or use a BBModel with one embedded PNG")?;
            texture::from_b64(&png)?
        };
        let extra = |key: &str| -> Result<Option<RgbaImage>> {
            if args.get(key).is_none() {
                return Ok(None);
            }
            let img = image(key)?;
            ensure!(
                img.dimensions() == base.dimensions(),
                "{key} dimensions differ from texture"
            );
            Ok(Some(img))
        };
        let emission = extra("emission")?;
        let reference = extra("reference")?;
        let size = [base.width(), base.height()];
        let scale = [0, 1].map(|i| f64::from(size[i]) / parsed.sheet[i]);
        let mut regions = BTreeMap::<Bounds, Region>::new();
        let mut faces = Vec::new();
        let mut invalid = Vec::new();
        for face in parsed.cubes.iter().flatten() {
            match mapping(face, scale, size) {
                Ok(mapped) => {
                    regions.entry(mapped.rect).or_default().uses += 1;
                    faces.push(mapped);
                }
                Err(reason) => invalid.push((face, reason)),
            }
        }
        let mut mask = cover(&regions, size)?;
        let mut report = scan(
            &mut mask,
            &base,
            emission.as_ref(),
            reference.as_ref(),
            gain,
        );
        inspect(&mut regions, &mask, size[0]);
        let expected = target.or_else(|| median(&faces));
        let mut modes = BTreeMap::new();
        let mut samples = Vec::new();
        let (mut uneven, mut clipped, mut changed) = (Vec::new(), Vec::new(), Vec::new());
        let mut bones = BTreeMap::new();
        for mapped in &faces {
            let region = &regions[&mapped.rect];
            let count = modes.entry(region.mode()).or_insert(0_usize);
            if *count == 0 && samples.len() < limit {
                samples.push(sample_face(&model, mapped, region));
            }
            *count += 1;
            if let Some(value) = expected {
                let offset = mapped.density.map(|d| (d - value).abs());
                let error = offset[0].max(offset[1]);
                if error > value * (tolerance + 1e-9) {
                    uneven.push((error, mapped));
                }
            }
            if region.clipped > 0 {
                clipped.push((region.clipped, mapped));
            }
            if region.changes.count > 0 {
                changed.push((region.changes.count, mapped));
                if let Some(group) = owner(&model, mapped.face) {
                    *bones.entry(group).or_insert(0_usize) += 1;
                }
            }
        }
        uneven.sort_by(|a, b| b.0.total_cmp(&a.0));
        clipped.sort_by_key(|row| std::cmp::Reverse(row.0));
        changed.sort_by_key(|row| std::cmp::Reverse(row.0));
        let invalid_examples: Vec<_> = invalid
            .iter()
            .take(limit)
            .map(|(f, reason)| {
                let mut item = address(&model, f);
                item["type"] = json!(reason);
                item
            })
            .collect();
        report["format"] = json!(parsed.format);
        report["texture_size"] = json!(size);
        report["cubes"] = json!(parsed.cubes.len());
        report["faces"] = json!(faces.len() + invalid.len());
        report["rectangles"] = json!(regions.len());
        report["invalid_faces"] = json!(invalid.len());
        report["invalid_examples"] = json!(invalid_examples);
        report["alpha"]["faces"] = json!(modes);
        report["alpha"]["examples"] = json!(samples);
        report["density"] = json!({
            "target":expected,"source":if target.is_some() {"explicit"} else {"median"},
            "tolerance":tolerance,"outlier_faces":uneven.len(),
            "examples":examples(&model, &regions, &uneven, limit)
        });
        if emission.is_some() {
            report["emission"]["clipped_faces"] = json!(clipped.len());
            report["emission"]["examples"] = examples(&model, &regions, &clipped, limit);
        }
        if reference.is_some() {
            let groups: Vec<_> = bones.iter().take(limit).map(|((path,name),count)| {
                json!({"path":path,"bone":name.chars().take(128).collect::<String>(),"faces":count})
            }).collect();
            report["changes"]["faces"] = json!(changed.len());
            report["changes"]["bone_count"] = json!(bones.len());
            report["changes"]["bones"] = json!(groups);
            report["changes"]["examples"] = examples(&model, &regions, &changed, limit);
        }
        report["truncated"] = json!(
            [
                invalid.len(),
                modes.len(),
                uneven.len(),
                clipped.len(),
                changed.len(),
                bones.len()
            ]
            .iter()
            .any(|n| *n > limit)
        );
        Ok(report)
    }
}

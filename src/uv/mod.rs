use crate::{
    App,
    storage::{json_bytes, model_format, text},
    texture::{self, EDGE},
};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod preview;
mod texture_audit;
pub(crate) use preview::cube_vertices;

type Point = [f64; 2];
pub(crate) const NAMES: [&str; 6] = ["west", "east", "down", "up", "north", "south"];
pub(crate) const VERTS: [[u8; 4]; 6] = [
    [2, 0, 1, 3],
    [7, 5, 4, 6],
    [1, 0, 4, 5],
    [2, 3, 7, 6],
    [6, 4, 0, 2],
    [3, 1, 5, 7],
];

pub(crate) struct Face {
    pub(crate) side: usize,
    pub(crate) location: String,
    size: Point,
    pub(crate) uv: [Point; 4],
}
struct Parsed {
    geo: bool,
    sheet: Point,
    cubes: Vec<Vec<Face>>,
}

pub(crate) fn vector<const N: usize>(v: &Value) -> Result<[f64; N]>
where
    [f64; N]: serde::de::DeserializeOwned,
{
    let data: [f64; N] = serde_json::from_value(v.clone())
        .with_context(|| format!("Expected vector of {N} numbers"))?;
    ensure!(
        data.iter().all(|n| n.is_finite() && n.abs() < 1e6),
        "Vector outside supported range"
    );
    Ok(data)
}

pub(crate) fn box_faces(cube: &mut Value, size: [f64; 3], mirrored: bool) -> Result<()> {
    let [u, v] = vector(&cube["uv"])?;
    let [x, y, z] = size;
    let mut boxes = [
        [z + x, z, z, y],
        [0., z, z, y],
        [x + z, z, x, -z],
        [z, 0., x, z],
        [z, z, x, y],
        [2. * z + x, z, x, y],
    ];
    if mirrored {
        boxes.swap(0, 1);
    }
    let mut faces = json!({});
    for (name, [mut l, t, mut w, h]) in NAMES.into_iter().zip(boxes) {
        if mirrored {
            l += w;
            w = -w;
        }
        faces[name] = json!({"uv":[u+l,v+t],"uv_size":[w,h]});
    }
    cube["uv"] = faces;
    if let Some(obj) = cube.as_object_mut() {
        obj.remove("mirror");
    }
    Ok(())
}

pub(crate) fn read_cube(cube: &Value, base: &str, geo: bool) -> Result<Vec<Face>> {
    let (a, b) = if geo {
        ([0.; 3], vector::<3>(&cube["size"])?)
    } else {
        (vector::<3>(&cube["from"])?, vector::<3>(&cube["to"])?)
    };
    let [x, y, z] = [0, 1, 2].map(|i| (b[i] - a[i]).abs());
    let field = if geo { "uv" } else { "faces" };
    let raw = cube[field]
        .as_object()
        .with_context(|| format!("Expected per-face UV at {base}"))?;
    let mut result = vec![];
    for (side, name) in NAMES.iter().enumerate() {
        let Some(f) = raw.get(*name) else { continue };
        ensure!(f.is_object(), "Invalid face at {base}/{name}");
        let dims = match side / 2 {
            0 => [z, y],
            1 => [x, z],
            _ => [x, y],
        };
        let [mut u, mut v, mut s, mut t] = if geo {
            let [u, v] = vector(&f["uv"])?;
            let [w, h] = if f.get("uv_size").is_some() {
                vector(&f["uv_size"])?
            } else {
                dims
            };
            [u, v, u + w, v + h]
        } else if f.get("uv").is_some() {
            vector::<4>(&f["uv"])?
        } else {
            match *name {
                "west" => [a[2], 16. - b[1], b[2], 16. - a[1]],
                "east" => [16. - b[2], 16. - b[1], 16. - a[2], 16. - a[1]],
                "down" => [a[0], 16. - b[2], b[0], 16. - a[2]],
                "up" => [a[0], a[2], b[0], b[2]],
                "north" => [16. - b[0], 16. - b[1], 16. - a[0], 16. - a[1]],
                _ => [a[0], 16. - b[1], b[0], 16. - a[1]],
            }
        };
        if geo && side / 2 == 1 {
            std::mem::swap(&mut u, &mut s);
            std::mem::swap(&mut v, &mut t);
        }
        let key = if geo { "uv_rotation" } else { "rotation" };
        let turn = match f.get(key) {
            None => 0,
            Some(n) => n.as_u64().context("Expected UV rotation in degrees")?,
        };
        ensure!(
            matches!(turn, 0 | 90 | 180 | 270),
            "Unsupported face rotation: {turn}"
        );
        let mut uv = [[u, v], [u, t], [s, t], [s, v]];
        uv.rotate_left(turn as usize / 90);
        result.push(Face {
            side,
            location: format!("{base}/{field}/{name}"),
            size: dims,
            uv,
        });
    }
    Ok(result)
}

pub fn crop_cube(cube: &Value, axis: usize, start: f64, end: f64) -> Result<Value> {
    anyhow::ensure!(
        axis < 3 && 0. <= start && start < end && end <= 1.,
        "Invalid cube interval"
    );
    let mut result = cube.clone();
    let mut origin: [f64; 3] = vector(&cube["origin"])?;
    let mut size: [f64; 3] = vector(&cube["size"])?;
    let mask = [4, 2, 1][axis];
    for face in read_cube(cube, "cube", true)? {
        let name = NAMES[face.side];
        if face.side / 2 == axis {
            if (face.side % 2 == 0 && start > 0.) || (face.side % 2 == 1 && end < 1.) {
                result["uv"].as_object_mut().unwrap().remove(name);
            }
            continue;
        }
        let corners = VERTS[face.side];
        let mut cropped = face.uv;
        for (i, uv) in cropped.iter_mut().enumerate() {
            let other = corners
                .iter()
                .position(|v| *v == corners[i] ^ mask)
                .context("Missing opposite UV corner")?;
            let fraction = if corners[i] & mask == 0 {
                start
            } else {
                1. - end
            };
            *uv = std::array::from_fn(|d| {
                face.uv[i][d] + fraction * (face.uv[other][d] - face.uv[i][d])
            });
        }
        let side = &mut result["uv"][name];
        let turn = side["uv_rotation"].as_u64().unwrap_or(0) as usize;
        cropped.rotate_right(turn / 90);
        if face.side / 2 == 1 {
            cropped.rotate_left(2);
        }
        let [u, v] = cropped[0];
        side["uv"] = json!([u, v]);
        side["uv_size"] = json!([cropped[2][0] - u, cropped[2][1] - v]);
    }
    origin[axis] += start * size[axis];
    size[axis] *= end - start;
    result["origin"] = json!(origin);
    result["size"] = json!(size);
    Ok(result)
}

fn parse(doc: &mut Value) -> Result<Parsed> {
    let mut cubes = Vec::new();
    let geo = model_format(doc)? == "geckolib";
    let sheet = if geo {
        let list = doc["minecraft:geometry"]
            .as_array_mut()
            .context("Expected geometry")?;
        ensure!(list.len() == 1, "Supply exactly one geometry");
        let g = &mut list[0];
        ensure!(g.is_object(), "Expected geometry object");
        let desc = &g["description"];
        let dims = [
            desc["texture_width"].as_f64().context("texture_width")?,
            desc["texture_height"].as_f64().context("texture_height")?,
        ];
        for (i, bone) in g["bones"]
            .as_array_mut()
            .context("Expected bones")?
            .iter_mut()
            .enumerate()
        {
            ensure!(bone.is_object(), "Expected a bone object at index {i}");
            let mirror = bone["mirror"] == true;
            if let Some(value) = bone.get_mut("cubes") {
                let items = value.as_array_mut().context("Expected an array of cubes")?;
                for (j, cube) in items.iter_mut().enumerate() {
                    ensure!(cube.is_object(), "Expected a cube object at {i}/{j}");
                    if cube["uv"].is_array() {
                        let size = vector::<3>(&cube["size"])?;
                        box_faces(cube, size, cube["mirror"].as_bool().unwrap_or(mirror))?;
                    }
                    cubes.push(read_cube(
                        cube,
                        &format!("/minecraft:geometry/0/bones/{i}/cubes/{j}"),
                        true,
                    )?);
                }
            }
        }
        dims
    } else {
        ensure!(
            model_format(doc)? == "java",
            "UV analysis requires an exported .geo.json or Java block model"
        );
        let mut textures = BTreeSet::new();
        for (i, cube) in doc["elements"]
            .as_array()
            .context("Expected elements")?
            .iter()
            .enumerate()
        {
            let faces = read_cube(cube, &format!("/elements/{i}"), false)?;
            for f in &faces {
                if let Some(id) = cube["faces"][NAMES[f.side]]["texture"].as_str() {
                    textures.insert(id);
                }
            }
            cubes.push(faces);
        }
        ensure!(
            textures.len() <= 1,
            "Use a model with a single texture atlas"
        );
        [16., 16.]
    };
    ensure!(
        sheet.iter().all(|v| *v > 0. && *v <= 65536.),
        "Invalid UV resolution"
    );
    ensure!(
        !cubes.is_empty() && cubes.len() <= 8192 && cubes.iter().any(|c| !c.is_empty()),
        "Expected 1..8192 textured cubes"
    );
    Ok(Parsed { geo, sheet, cubes })
}

pub(crate) fn pixels(f: &Face, scale: Point) -> [Point; 4] {
    f.uv.map(|p| [p[0] * scale[0], p[1] * scale[1]])
}

fn span(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn sample(img: &RgbaImage, uv: &[Point; 4], s: f64, t: f64) -> texture::Pixel {
    let [x, y] = [0, 1].map(|i| uv[0][i] + s * (uv[3][i] - uv[0][i]) + t * (uv[1][i] - uv[0][i]));
    let at = |n: f64, m: u32| ((n + 1e-8).floor() as u32).min(m - 1);
    *img.get_pixel(at(x, img.width()), at(y, img.height()))
}

fn check_seams(
    faces: &[Face],
    scale: Point,
    img: &RgbaImage,
    budget: &mut usize,
) -> Result<(usize, Vec<Value>)> {
    let mut edges: BTreeMap<(u8, u8), (&str, [Point; 4])> = BTreeMap::new();
    let mut checked = 0;
    let mut issues = vec![];
    for f in faces {
        let corners = VERTS[f.side];
        let uv = pixels(f, scale);
        for i in 0..4 {
            let j = (i + 1) % 4;
            let (a, b) = if corners[i] < corners[j] {
                (i, j)
            } else {
                (j, i)
            };
            let key = (corners[a], corners[b]);
            let (Some((other, old)), current) = (
                edges.remove(&key),
                [uv[a], uv[b], uv[(a + 2) % 4], uv[(b + 2) % 4]],
            ) else {
                edges.insert(
                    key,
                    (
                        &f.location,
                        [uv[a], uv[b], uv[(a + 2) % 4], uv[(b + 2) % 4]],
                    ),
                );
                continue;
            };
            checked += 1;
            let width = span(current[0], current[1]);
            let old_width = span(old[0], old[1]);
            let n = (width.max(old_width) - 1e-7).ceil().clamp(1., 4096.) as usize;
            *budget = budget.checked_sub(n).context("Too many edge samples")?;
            let differs = (width - old_width).abs() > 1e-4
                || (0..n).any(|k| {
                    let t = (k as f64 + 0.5) / n as f64;
                    sample(img, &old, 0.00001, t) != sample(img, &current, 0.00001, t)
                });
            if differs {
                issues.push(json!({"type":"edge","faces":[other,f.location]}));
            }
        }
    }
    Ok((checked, issues))
}

fn audit(
    doc: &Parsed,
    img: Option<&RgbaImage>,
    tolerance: f64,
    limit: usize,
    physical: Point,
) -> Result<Value> {
    let scale = [physical[0] / doc.sheet[0], physical[1] / doc.sheet[1]];
    let (mut count, mut stretched, mut outside, mut empty, mut seams, mut checked) =
        (0, 0, 0, 0, 0, 0);
    let mut worst = 1_f64;
    let mut budget = 32_000_000;
    let mut issues = vec![];
    for cube in &doc.cubes {
        let mut clean = true;
        for f in cube {
            count += 1;
            let uv = pixels(f, scale);
            let u = span(uv[0], uv[3]);
            let v = span(uv[0], uv[1]);
            let kind = if uv
                .iter()
                .any(|p| (0..2).any(|i| p[i] < -1e-5 || p[i] > physical[i] + 1e-5))
            {
                outside += 1;
                clean = false;
                Some(("bounds", 0.))
            } else if u * v < 1e-10 || f.size[0] * f.size[1] < 1e-10 {
                empty += 1;
                clean = false;
                Some(("degenerate", 0.))
            } else {
                let r = (u * f.size[1]) / (v * f.size[0]);
                let ratio = r.max(1. / r);
                worst = worst.max(ratio);
                if ratio > 1. + tolerance {
                    stretched += 1;
                    Some(("stretch", ratio))
                } else {
                    None
                }
            };
            if let Some((kind, ratio)) = kind
                && issues.len() < limit
            {
                issues.push(json!({"type":kind,"face":f.location,"units":f.size,"pixels":[u,v],"ratio":ratio}));
            }
        }
        if clean && let Some(bitmap) = img {
            let (n, differences) = check_seams(cube, scale, bitmap, &mut budget)?;
            checked += n;
            seams += differences.len();
            issues.extend(
                differences
                    .into_iter()
                    .take(limit.saturating_sub(issues.len())),
            );
        }
    }
    Ok(
        json!({"cubes":doc.cubes.len(),"faces":count,"texture_size":physical,"stretched":stretched,"out_of_bounds":outside,"degenerate":empty,"worst_ratio":worst,"checked_edges":checked,"different_edges":seams,"issues":issues,"tolerance":tolerance}),
    )
}

pub fn audit_bitmap(model: &Value, bitmap: &RgbaImage) -> Result<Value> {
    let parsed = parse(&mut model.clone())?;
    let size = [f64::from(bitmap.width()), f64::from(bitmap.height())];
    audit(&parsed, Some(bitmap), 0.02, 8, size)
}

struct Tile<'a> {
    cube: usize,
    face: &'a Face,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
}

fn arrange(tiles: &mut [Tile], edge: u32, pad: u32) -> bool {
    let (mut x, mut y, mut row) = (0, 0, 0);
    for tile in tiles {
        let w = tile.width + pad * 2;
        let h = tile.height + pad * 2;
        if w > edge || h > edge {
            return false;
        }
        if x + w > edge {
            x = 0;
            y += row;
            row = 0;
        }
        if y + h > edge {
            return false;
        }
        tile.x = x + pad;
        tile.y = y + pad;
        row = row.max(h);
        x += w;
    }
    true
}

type Texel = (u32, u32);

fn border(tile: &Tile, side: usize) -> Vec<Texel> {
    let x = tile.x;
    let y = tile.y;
    let right = x + tile.width - 1;
    let bottom = y + tile.height - 1;
    match side {
        0 => (y..=bottom).map(|p| (x, p)).collect(),
        1 => (x..=right).map(|p| (p, bottom)).collect(),
        2 => (y..=bottom).rev().map(|p| (right, p)).collect(),
        _ => (x..=right).rev().map(|p| (p, y)).collect(),
    }
}

fn match_borders(tiles: &[&Tile], atlas: &mut RgbaImage) -> Result<usize> {
    let mut edges = BTreeMap::new();
    let mut pairs: BTreeMap<Texel, Vec<Texel>> = BTreeMap::new();
    for tile in tiles {
        let corners = VERTS[tile.face.side];
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let key = (a.min(b), a.max(b));
            let mut here = border(tile, i);
            if a > b {
                here.reverse();
            }
            if let Some(other) = edges.remove(&key) {
                let other: Vec<Texel> = other;
                ensure!(other.len() == here.len(), "Mismatched paired edge lengths");
                for (u, v) in here.into_iter().zip(other) {
                    pairs.entry(u).or_default().push(v);
                    pairs.entry(v).or_default().push(u);
                }
            } else {
                edges.insert(key, here);
            }
        }
    }
    let mut changed = 0;
    while let Some((&start, _)) = pairs.first_key_value() {
        let mut group = vec![];
        let mut stack = vec![start];
        let mut colors = BTreeMap::new();
        while let Some(p) = stack.pop() {
            if let Some(next) = pairs.remove(&p) {
                stack.extend(next);
                group.push(p);
                let pixel = atlas.get_pixel(p.0, p.1).0;
                let tally = colors
                    .entry(pixel)
                    .or_insert((0usize, pixel[3], std::cmp::Reverse(p)));
                tally.0 += 1;
            }
        }
        let (color, _) = colors
            .into_iter()
            .max_by_key(|(_, rank)| *rank)
            .context("Empty edge group")?;
        for (x, y) in group {
            let target = atlas.get_pixel_mut(x, y);
            if target.0 != color {
                *target = image::Rgba(color);
                changed += 1;
            }
        }
    }
    Ok(changed)
}

fn extend_borders(tiles: &[Tile], atlas: &mut RgbaImage, pad: u32) {
    if pad == 0 {
        return;
    }
    for t in tiles {
        let right = t.x + t.width - 1;
        let bottom = t.y + t.height - 1;
        for y in t.y - pad..=bottom + pad {
            for x in t.x - pad..=right + pad {
                let u = x.clamp(t.x, right);
                let v = y.clamp(t.y, bottom);
                if (u, v) != (x, y) {
                    atlas.put_pixel(x, y, *atlas.get_pixel(u, v));
                }
            }
        }
    }
}

fn pack(
    doc: &Parsed,
    model: &mut Value,
    img: Option<&RgbaImage>,
    density: f64,
    pad: u32,
    match_edges: bool,
) -> Result<(RgbaImage, usize)> {
    let mut tiles = vec![];
    for (cube, faces) in doc.cubes.iter().enumerate() {
        for f in faces {
            let [w, h] = f.size.map(|n| n * density);
            ensure!(
                w > 0. && h > 0. && w <= EDGE as f64 && h <= EDGE as f64,
                "Invalid size at {}",
                f.location
            );
            tiles.push(Tile {
                cube,
                face: f,
                width: (w - 1e-7).ceil().max(1.) as u32,
                height: (h - 1e-7).ceil().max(1.) as u32,
                x: 0,
                y: 0,
            });
        }
    }
    tiles.sort_by_key(|t| std::cmp::Reverse((t.height, t.width)));
    let edge = [16, 32, 64, 128, 256, 512, 1024, 2048]
        .into_iter()
        .find(|&edge| arrange(&mut tiles, edge, pad))
        .context("Atlas exceeds 2048 px. Lower density or padding")?;
    let mut atlas = RgbaImage::new(edge, edge);
    let scale = img
        .map(|src| {
            [
                src.width() as f64 / doc.sheet[0],
                src.height() as f64 / doc.sheet[1],
            ]
        })
        .unwrap_or([1., 1.]);
    let units = if doc.geo { 1. } else { 16. / edge as f64 };
    for tile in &tiles {
        let f = tile.face;
        let uv = pixels(f, scale);
        let [w, h] = f.size.map(|n| n * density);
        let left = (tile.width as f64 - w) * 0.5;
        let top = (tile.height as f64 - h) * 0.5;
        let (x, y) = (tile.x, tile.y);
        if let Some(src) = img {
            ensure!(
                uv.iter().all(|p| p[0] >= -0.00001
                    && p[1] >= -0.00001
                    && p[0] <= src.width() as f64 + 0.00001
                    && p[1] <= src.height() as f64 + 0.00001),
                "Source UV is out of bounds at {}",
                f.location
            );
        }
        for j in y..y + tile.height {
            for i in x..x + tile.width {
                let u = i - x;
                let v = j - y;
                let pixel = if let Some(src) = img {
                    sample(
                        src,
                        &uv,
                        ((u as f64 + 0.5 - left) / w).clamp(0.000001, 0.999999),
                        ((v as f64 + 0.5 - top) / h).clamp(0.000001, 0.999999),
                    )
                } else if (u + v) % 2 == 0 {
                    image::Rgba([181, 133, 227, 255])
                } else {
                    image::Rgba([64, 48, 90, 255])
                };
                atlas.put_pixel(i, j, pixel);
            }
        }
        let a = x as f64 + left;
        let b = y as f64 + top;
        let entry = model
            .pointer_mut(&f.location)
            .context("Face disappeared")?
            .as_object_mut()
            .context("Expected face object")?;
        if doc.geo {
            entry.remove("uv_rotation");
            let flipped = f.side / 2 == 1;
            entry.insert(
                "uv".into(),
                if flipped {
                    json!([a + w, b + h])
                } else {
                    json!([a, b])
                },
            );
            entry.insert(
                "uv_size".into(),
                if flipped {
                    json!([-w, -h])
                } else {
                    json!([w, h])
                },
            );
        } else {
            entry.remove("rotation");
            entry.insert(
                "uv".into(),
                json!([a * units, b * units, (a + w) * units, (b + h) * units]),
            );
        }
    }
    if doc.geo {
        let d = &mut model["minecraft:geometry"][0]["description"];
        d["texture_width"] = json!(edge);
        d["texture_height"] = json!(edge);
    } else {
        model["texture_size"] = json!([edge, edge]);
    }
    let mut changed = 0;
    if match_edges {
        let mut by_cube = vec![vec![]; doc.cubes.len()];
        for tile in &tiles {
            by_cube[tile.cube].push(tile);
        }
        for group in by_cube {
            changed += match_borders(&group, &mut atlas)?;
        }
    }
    extend_borders(&tiles, &mut atlas, pad);
    Ok((atlas, changed))
}

impl App {
    pub fn uv_tool(&self, a: &Value, packing: bool) -> Result<Value> {
        let mut clips = None;
        let (mut doc, img) = if a.get("project").is_some() {
            ensure!(
                a.get("animations").is_none(),
                "Live projects already include their animations"
            );
            ensure!(
                a.get("source").is_none() && a.get("model").is_none(),
                "Choose a project or file"
            );
            let reply=self.editor("export",&json!({"project":a["project"],"revision":a["revision"],"instance":a["instance"],"format":"native","texture":a["texture"]}))?;
            if packing {
                clips = reply.get("animations").cloned();
            }
            (
                reply["model"].clone(),
                reply["data"].as_str().map(texture::from_b64).transpose()?,
            )
        } else {
            ensure!(
                a.get("model").is_none() || a.get("source").is_none(),
                "Choose source or model"
            );
            let model = if let Some(doc) = a.get("model") {
                doc.clone()
            } else {
                self.read_geometry(text(a, "source")?)?
            };
            if let Some(path) = a["animations"].as_str() {
                let file = self.read_json(path)?;
                ensure!(
                    model_format(&model)? == "geckolib" && model_format(&file)? == "animations",
                    "Supply GeckoLib geometry and animation files"
                );
                clips = Some(file);
            }
            let image = a["texture"]
                .as_str()
                .map(|name| texture::decode(&self.read(name, &["png"])?))
                .transpose()?;
            (model, image)
        };
        let parsed = parse(&mut doc)?;
        let tolerance = a
            .get("tolerance")
            .map(|v| v.as_f64().context("Expected numeric tolerance"))
            .transpose()?
            .unwrap_or(0.02);
        ensure!((0.0..=10.).contains(&tolerance), "Invalid tolerance");
        if !packing {
            let physical = match &img {
                Some(p) => [p.width() as f64, p.height() as f64],
                None if !parsed.geo && doc.get("texture_size").is_some() => {
                    vector(&doc["texture_size"])?
                }
                None => parsed.sheet,
            };
            ensure!(physical.iter().all(|n| *n > 0.), "Invalid texture size");
            let cap = a["limit"].as_u64().unwrap_or(24).min(512) as usize;
            return audit(&parsed, img.as_ref(), tolerance, cap, physical);
        }
        let density = a
            .get("density")
            .map(|v| v.as_f64().context("Expected density"))
            .transpose()?
            .unwrap_or(1.);
        let pad = a
            .get("padding")
            .map(|v| v.as_u64().context("Expected integer padding"))
            .transpose()?
            .unwrap_or(1);
        ensure!(
            (0.0625..=64.).contains(&density) && pad <= 8,
            "Use density 0.0625..64, padding 0..8"
        );
        let match_edges = a["match_edges"] == true;
        ensure!(
            !match_edges || img.is_some(),
            "Matching edges requires a source texture"
        );
        let (atlas, changed) = pack(
            &parsed,
            &mut doc,
            img.as_ref(),
            density,
            pad as u32,
            match_edges,
        )?;
        let report = audit(
            &parse(&mut doc)?,
            Some(&atlas),
            tolerance,
            12,
            [atlas.width() as f64, atlas.height() as f64],
        )?;
        ensure!(
            report["out_of_bounds"] == 0 && report["degenerate"] == 0,
            "Packed result failed validation"
        );
        let filename = if parsed.geo {
            "model.geo.json"
        } else {
            "model.json"
        };
        let mut files = vec![
            (filename.into(), json_bytes(&doc)?),
            ("texture.png".into(), texture::encode(&atlas)?),
        ];
        if let Some(clips) = clips {
            files.push(("model.animation.json".into(), json_bytes(&clips)?));
        }
        let mut result = self.folder(text(a, "out")?, files)?;
        result["report"] = report;
        result["edge_pixels_changed"] = json!(changed);
        result["density"] = json!(density);
        result["checkerboard"] = json!(img.is_none());
        if a["preview"] != false {
            result["png_base64"] = json!(texture::to_b64(&atlas)?);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_pack() -> Result<()> {
        let mut model = json!({"minecraft:geometry":[{
            "description":{"texture_width":32,"texture_height":32},
            "bones":[{"name":"link","cubes":[{
                "origin":[0,0,0],"size":[3.464101615,0.5,0.5],
                "uv":{"north":{"uv":[1,1],"uv_size":[1,1]},"up":{"uv":[2,1],"uv_size":[1,1]}}
            }]}]
        }]});
        let parsed = parse(&mut model)?;
        let before = audit(&parsed, None, 0.02, 12, parsed.sheet)?;
        assert_eq!(before["stretched"], 2);
        assert!((before["worst_ratio"].as_f64().unwrap() - 6.92820323).abs() < 1e-8);
        let original = model["minecraft:geometry"][0]["bones"][0]["cubes"][0]["size"].clone();
        let (atlas, _) = pack(&parsed, &mut model, None, 2., 1, false)?;
        let next = parse(&mut model)?;
        let after = audit(&next, Some(&atlas), 0.000001, 12, next.sheet)?;
        assert_eq!(after["stretched"], 0);
        assert_eq!(after["out_of_bounds"], 0);
        assert_eq!(
            model["minecraft:geometry"][0]["bones"][0]["cubes"][0]["size"],
            original
        );
        Ok(())
    }
}

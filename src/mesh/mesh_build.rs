use crate::{
    App, LIMIT,
    animation::animation_sync::valid_label,
    mesh::Face,
    scene::{Vertex, cross, dot, sub},
    storage::{json_bytes, text},
    texture,
    uv::vector,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, f64::consts::TAU, path::Path};

const CAPACITY: usize = 65_536;

#[derive(Default)]
struct Counts {
    vertices: usize,
    faces: usize,
}

impl Counts {
    fn reserve(&mut self, vertices: usize, faces: usize) -> Result<()> {
        ensure!(
            (3..=CAPACITY - self.vertices).contains(&vertices)
                && (1..=CAPACITY - self.faces).contains(&faces),
            "Use at least three vertices and one face per mesh, at most {CAPACITY} of each per project"
        );
        self.vertices += vertices;
        self.faces += faces;
        Ok(())
    }
}

enum Band {
    Strip([f64; 4]),
    Disk([f64; 3]),
}

impl Band {
    fn read(value: &Value, radii: [f64; 2]) -> Result<Self> {
        if value.is_object() {
            fields(value, &["disk"])?;
            let disk = vector::<3>(&value["disk"])?;
            ensure!(
                disk[2] > 0. && radii[0] != radii[1],
                "A disk needs positive scale and distinct radii"
            );
            Ok(Self::Disk(disk))
        } else {
            let strip = vector::<4>(value)?;
            ensure!(
                strip[0] != strip[2] && strip[1] != strip[3],
                "Empty UV band"
            );
            Ok(Self::Strip(strip))
        }
    }

    fn coordinate(&self, radius: f64, direction: [f64; 2], phase: f64, upper: bool) -> [f64; 2] {
        match *self {
            Self::Disk([x, y, scale]) => [
                x + direction[0] * radius * scale,
                y + direction[1] * radius * scale,
            ],
            Self::Strip([u0, v0, u1, v1]) => {
                let u = if phase == 1. {
                    u1
                } else {
                    u0 + (u1 - u0) * phase
                };
                [u, if upper { v1 } else { v0 }]
            }
        }
    }
}

struct Geometry {
    vertices: Vec<Vertex>,
    faces: Vec<Face>,
}

fn uuid(project: &str, role: &str, key: &str) -> String {
    let mut hash = Sha256::digest(format!(
        "blockbench_mcp/mesh_build\0{project}\0{role}\0{key}"
    ));
    hash[6] = 0x80 | (hash[6] & 15);
    hash[8] = 0x80 | (hash[8] & 63);
    let hex = format!("{hash:x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn vertex_key(mut index: usize) -> String {
    let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut key = [b'v'; 4];
    for digit in key[1..].iter_mut().rev() {
        *digit = alphabet[index % alphabet.len()];
        index /= alphabet.len();
    }
    key.into_iter().map(char::from).collect()
}

fn fields(data: &Value, allowed: &[&str]) -> Result<()> {
    for name in data.as_object().context("Expected an object")?.keys() {
        ensure!(allowed.contains(&name.as_str()), "Unknown field {name}");
    }
    Ok(())
}

impl Face {
    fn from_indices(data: &Value) -> Result<Self> {
        fields(data, &["indices", "uv"])?;
        let indices = data["indices"]
            .as_array()
            .filter(|v| (3..=4).contains(&v.len()))
            .context("Use a triangle or quad")?;
        let uv = data["uv"]
            .as_array()
            .filter(|v| v.len() == indices.len())
            .context("Use one UV pair per vertex")?;
        let indices = indices
            .iter()
            .map(|n| {
                n.as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .context("Use unsigned vertex indices")
            })
            .collect::<Result<_>>()?;
        let uv = uv.iter().map(vector).collect::<Result<_>>()?;
        Ok(Self { indices, uv })
    }

    fn export(&self, points: &[Vertex], keys: &[String], size: [f64; 2]) -> Result<Value> {
        let n = self.indices.len();
        let mut order = Vec::with_capacity(n);
        let mut mapping = Map::new();
        for (&idx, &[u, v]) in self.indices.iter().zip(&self.uv) {
            let key = keys.get(idx).context("Vertex index outside this mesh")?;
            ensure!(
                (0.0..=size[0]).contains(&u) && (0.0..=size[1]).contains(&v),
                "UV outside texture"
            );
            ensure!(
                mapping.insert(key.clone(), json!([u, v])).is_none(),
                "Repeated vertex index"
            );
            order.push(key);
        }
        let point = |i: usize| points[self.indices[i % n]];
        let edge = |i| sub(point(i + 1), point(i));
        let normal = cross(edge(0), edge(1));
        if n == 4 {
            let span = (0..4).map(|i| dot(edge(i), edge(i))).fold(1., f64::max);
            let error = dot(normal, sub(point(3), point(0)));
            ensure!(
                error * error <= 1e-12 * span * dot(normal, normal),
                "Nonplanar quad, split the face into triangles"
            );
        }
        ensure!(
            (0..n).all(|i| dot(normal, cross(edge(i), edge(i + 1))) > 0.),
            "Degenerate or crossed face, use ordered vertices of a convex polygon"
        );
        let mut face = json!({"vertices":order,"texture":0});
        face["uv"] = Value::Object(mapping);
        Ok(face)
    }
}

impl Geometry {
    fn read(data: &Value, counts: &mut Counts) -> Result<Self> {
        fields(
            data,
            &["name", "origin", "group", "vertices", "faces", "lathe"],
        )?;
        if let Some(lathe) = data.get("lathe") {
            ensure!(
                data.get("vertices").is_none() && data.get("faces").is_none(),
                "Choose lathe or explicit vertices and faces"
            );
            return Self::lathe(lathe, counts);
        }
        let vertices = data["vertices"].as_array().context("Missing vertices")?;
        let faces = data["faces"].as_array().context("Missing faces")?;
        counts.reserve(vertices.len(), faces.len())?;
        let vertices = vertices.iter().map(vector).collect::<Result<_>>()?;
        let faces = faces
            .iter()
            .enumerate()
            .map(|(i, f)| Face::from_indices(f).with_context(|| format!("Invalid face {i}")))
            .collect::<Result<_>>()?;
        Ok(Self { vertices, faces })
    }

    fn lathe(data: &Value, counts: &mut Counts) -> Result<Self> {
        fields(data, &["center", "segments", "profile", "bands", "start"])?;
        let [cx, cy, cz] = data
            .get("center")
            .map(vector)
            .transpose()
            .context("Invalid lathe center")?
            .unwrap_or([0.; 3]);
        let steps = data["segments"]
            .as_u64()
            .filter(|n| (3..=4096).contains(n))
            .context("Use 3..4096 lathe segments")? as usize;
        let start = data
            .get("start")
            .map(|v| {
                v.as_f64()
                    .filter(|n| n.is_finite())
                    .context("Expected lathe start in degrees")
            })
            .transpose()?
            .unwrap_or(0.)
            .rem_euclid(360.)
            .to_radians();
        let profile = data["profile"]
            .as_array()
            .context("Missing lathe profile")?;
        let bands = data["bands"].as_array().context("Missing lathe bands")?;
        ensure!(
            !bands.is_empty()
                && bands.len() <= CAPACITY / steps
                && profile.len() == bands.len() + 1,
            "Use one UV band per profile interval, at most {CAPACITY} faces"
        );
        let profile = profile
            .iter()
            .map(vector::<2>)
            .collect::<Result<Vec<_>>>()?;
        let last = profile.len() - 1;
        let closed = profile[0] == profile[last];
        let mut count = 0;
        for (i, &[r, _]) in profile.iter().enumerate() {
            ensure!(
                r > 0. || (r == 0. && (i == 0 || i == last) && !closed),
                "Expected positive radii, with optional poles at the ends"
            );
            if i > 0 {
                ensure!(
                    profile[i - 1] != profile[i] && (r > 0. || profile[i - 1][0] > 0.),
                    "Empty profile interval at {}",
                    i - 1
                );
            }
            if !closed || i != last {
                count += if r == 0. { 1 } else { steps };
            }
        }
        counts.reserve(count, bands.len() * steps)?;
        let mut vertices = Vec::with_capacity(count);
        let mut faces = Vec::with_capacity(bands.len() * steps);
        let mut rings = Vec::with_capacity(profile.len());
        let directions: Vec<_> = (0..steps)
            .map(|k| {
                let (s, c) = (start + TAU * k as f64 / steps as f64).sin_cos();
                let clean = |x: f64| if x.abs() < 1e-14 { 0. } else { x };
                [clean(s), clean(c)]
            })
            .collect();
        for (i, &[r, y]) in profile.iter().enumerate() {
            if closed && i == last {
                rings.push(0);
                continue;
            }
            rings.push(vertices.len());
            if r == 0. {
                vertices.push([cx, cy + y, cz]);
            } else {
                vertices.extend(
                    directions
                        .iter()
                        .map(|&[s, c]| [cx + s * r, cy + y, cz + c * r]),
                );
            }
        }
        for (i, band) in bands.iter().enumerate() {
            let radii = [profile[i][0], profile[i + 1][0]];
            let mapping = Band::read(band, radii).with_context(|| format!("Invalid band {i}"))?;
            for k in 0..steps {
                let mut indices = Vec::with_capacity(4);
                let mut uv = Vec::with_capacity(4);
                for (row, j) in [(0, k), (0, k + 1), (1, k + 1), (1, k)] {
                    let r = radii[row];
                    if r == 0. && j != k {
                        continue;
                    }
                    let offset = if r == 0. { 0 } else { j % steps };
                    indices.push(rings[i + row] + offset);
                    let edge = if r == 0. { k as f64 + 0.5 } else { j as f64 };
                    uv.push(mapping.coordinate(
                        r,
                        directions[offset],
                        edge / steps as f64,
                        row == 1,
                    ));
                }
                faces.push(Face { indices, uv });
            }
        }
        Ok(Self { vertices, faces })
    }

    fn export(mut self, name: &str, id: &str, origin: Vertex, size: [f64; 2]) -> Result<Value> {
        let mut vertices = Map::new();
        let mut keys = Vec::with_capacity(self.vertices.len());
        for (n, point) in self.vertices.iter_mut().enumerate() {
            ensure!(
                point.iter().all(|v| v.abs() < 1e6),
                "World vertex outside supported range"
            );
            *point = sub(*point, origin);
            ensure!(
                point.iter().all(|v| v.abs() < 1e6),
                "Local vertex outside supported range"
            );
            let key = vertex_key(n);
            vertices.insert(key.clone(), json!(point));
            keys.push(key);
        }
        let mut faces = Map::new();
        for (n, face) in self.faces.iter().enumerate() {
            let polygon = face
                .export(&self.vertices, &keys, size)
                .with_context(|| format!("Invalid face {n}"))?;
            faces.insert(format!("f{n:07x}"), polygon);
        }
        let mut element = json!({"name":name,"type":"mesh","uuid":id,"origin":origin,"rotation":[0,0,0],
            "visibility":true,"export":true,"locked":false,"shading":"flat","color":0});
        element["vertices"] = Value::Object(vertices);
        element["faces"] = Value::Object(faces);
        Ok(element)
    }
}

impl App {
    pub(crate) fn mesh_build(&self, args: &Value) -> Result<Value> {
        let name = text(args, "name")?;
        valid_label(name).context("Invalid project name")?;
        let out = text(args, "out")?;
        self.path(out, &["bbmodel"], false)?;
        let meshes = args["meshes"]
            .as_array()
            .filter(|a| (1..=1024).contains(&a.len()))
            .context("Use 1..1024 meshes")?;
        let path = text(args, "texture")?;
        let bytes = self.read(path, &["png"])?;
        ensure!(
            bytes.len().div_ceil(3) * 4 < LIMIT,
            "Embedded PNG exceeds project size limit"
        );
        let (width, height) = texture::decode(&bytes)?.dimensions();
        let size = [f64::from(width), f64::from(height)];
        let mut counts = Counts::default();
        let mut elements = Vec::with_capacity(meshes.len());
        let mut groups = Vec::new();
        let mut outliner = Vec::new();
        let mut owners = BTreeMap::new();
        for (n, data) in meshes.iter().enumerate() {
            let label = text(data, "name")?;
            valid_label(label).context("Invalid mesh name")?;
            let origin = data
                .get("origin")
                .map(vector)
                .transpose()?
                .unwrap_or([0.; 3]);
            let id = uuid(name, "mesh", &n.to_string());
            let element = Geometry::read(data, &mut counts)
                .and_then(|mesh| mesh.export(label, &id, origin, size))
                .with_context(|| format!("Invalid mesh {n} ({label})"))?;
            elements.push(element);
            if let Some(group) = data.get("group") {
                let group = group.as_str().context("Expected group name")?;
                valid_label(group).context("Invalid group name")?;
                let index=*owners.entry(group).or_insert_with(|| {
                    let index=outliner.len();
                    let key=uuid(name,"group",group);
                    groups.push(json!({"name":group,"uuid":key,"origin":[0,0,0],"rotation":[0,0,0],
                        "children":[],"isOpen":false,"visibility":true,"export":true,"locked":false}));
                    outliner.push(json!({"uuid":key,"children":[]}));
                    index
                });
                outliner[index]["children"]
                    .as_array_mut()
                    .context("Missing group children")?
                    .push(json!(id));
            } else {
                outliner.push(json!(id));
            }
        }
        let filename = Path::new(path)
            .file_name()
            .context("Missing texture filename")?
            .to_string_lossy();
        let mut doc = json!({"meta":{"format_version":"5.0","model_format":"free","box_uv":false},
            "name":name,"model_identifier":name,"resolution":{"width":width,"height":height},
            "textures":[{"name":filename,"id":"0","uuid":uuid(name,"texture","0"),"file_format":"png",
                "width":width,"height":height,"uv_width":width,"uv_height":height,"internal":true,
                "visible":true,"render_mode":"default","render_sides":"auto","layers_enabled":false}]});
        doc["textures"][0]["source"] =
            Value::String(format!("data:image/png;base64,{}", STANDARD.encode(bytes)));
        doc["groups"] = Value::Array(groups);
        doc["elements"] = Value::Array(elements);
        doc["outliner"] = Value::Array(outliner);
        self.write(out, &["bbmodel"], &json_bytes(&doc)?)?;
        Ok(
            json!({"format":"bbmodel","file":out,"meshes":meshes.len(),"vertices":counts.vertices,"faces":counts.faces}),
        )
    }
}

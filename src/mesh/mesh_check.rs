use crate::{
    App,
    mesh::{Face, Mesh, MeshScene, read_scene},
    scene::{Vertex, cross, dot, sub},
    storage::{json_bytes, text},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufWriter, Write},
};

#[derive(Serialize)]
struct Bounds {
    min: Vertex,
    max: Vertex,
}

#[derive(Default, Serialize)]
struct Metrics {
    vertices: usize,
    faces: usize,
    triangles: usize,
    quads: usize,
    edges: usize,
    components: usize,
    open_edges: usize,
    inconsistent_edges: usize,
    non_manifold_edges: usize,
    degenerate_faces: usize,
    degenerate_uv: usize,
    uv_out_of_bounds: usize,
    inverted_components: usize,
    zero_volume_components: usize,
    signed_volume: f64,
    bounds: Option<Bounds>,
}

impl Metrics {
    fn include(&mut self, p: Vertex) {
        let bounds = self.bounds.get_or_insert(Bounds { min: p, max: p });
        for (i, value) in p.into_iter().enumerate() {
            bounds.min[i] = bounds.min[i].min(value);
            bounds.max[i] = bounds.max[i].max(value);
        }
    }

    fn merge(&mut self, other: &Self) {
        self.vertices += other.vertices;
        self.faces += other.faces;
        self.triangles += other.triangles;
        self.quads += other.quads;
        self.edges += other.edges;
        self.components += other.components;
        self.open_edges += other.open_edges;
        self.inconsistent_edges += other.inconsistent_edges;
        self.non_manifold_edges += other.non_manifold_edges;
        self.degenerate_faces += other.degenerate_faces;
        self.degenerate_uv += other.degenerate_uv;
        self.uv_out_of_bounds += other.uv_out_of_bounds;
        self.inverted_components += other.inverted_components;
        self.zero_volume_components += other.zero_volume_components;
        self.signed_volume += other.signed_volume;
        if let Some(bounds) = &other.bounds {
            self.include(bounds.min);
            self.include(bounds.max);
        }
    }

    fn report(&self) -> Result<Value> {
        ensure!(self.signed_volume.is_finite(), "Mesh volume overflow");
        let holes = self.open_edges + self.non_manifold_edges + self.degenerate_faces;
        let count = holes
            + self.inconsistent_edges
            + self.degenerate_uv
            + self.uv_out_of_bounds
            + self.inverted_components
            + self.zero_volume_components;
        let mut result = serde_json::to_value(self)?;
        result["ok"] = json!(count == 0);
        result["closed"] = json!(self.faces > 0 && holes == 0);
        result["issue_count"] = json!(count);
        Ok(result)
    }
}

struct Samples {
    limit: usize,
    issues: Vec<Value>,
}

impl Samples {
    fn record(&mut self, mesh: usize, kind: &str, detail: impl FnOnce() -> Value) {
        if self.issues.len() < self.limit {
            let mut issue = detail();
            issue["mesh"] = json!(mesh);
            issue["type"] = json!(kind);
            self.issues.push(issue);
        }
    }
}

fn corners(mesh: &Mesh, face: &Face) -> Result<[Vertex; 4]> {
    let n = face.indices.len();
    ensure!(
        matches!(n, 3 | 4)
            && face.uv.len() == n
            && face.indices.iter().all(|&i| i < mesh.vertices.len()),
        "Invalid polygon in mesh {}",
        mesh.name
    );
    Ok(std::array::from_fn(|i| mesh.vertices[face.indices[i % n]]))
}

fn normal(p: [Vertex; 4], n: usize) -> Option<Vertex> {
    let area = cross(sub(p[2], p[0]), sub(p[3], p[1]));
    let length = dot(area, area).sqrt();
    if !length.is_finite() || length == 0. {
        return None;
    }
    let mut reversed = 0;
    for i in 0..n {
        let first = sub(p[(i + 1) % n], p[i]);
        let second = sub(p[(i + 2) % n], p[(i + 1) % n]);
        let turn = cross(first, second);
        if dot(turn, turn) <= 1e-24 * dot(first, first) * dot(second, second) {
            return None;
        }
        reversed += usize::from(dot(turn, area) < 0.);
    }
    (reversed < 2).then(|| area.map(|x| x / length))
}

struct Edge {
    first: usize,
    last: usize,
    balance: i32,
    count: usize,
}

fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i];
    }
    i
}

fn topology(mesh: &Mesh, parents: &mut [usize]) -> BTreeMap<(usize, usize), Edge> {
    let mut edges = BTreeMap::new();
    for (index, face) in mesh.faces.iter().enumerate() {
        for (i, &a) in face.indices.iter().enumerate() {
            let b = face.indices[(i + 1) % face.indices.len()];
            if a == b {
                continue;
            }
            let direction = if a < b { 1 } else { -1 };
            let edge = edges.entry((a.min(b), a.max(b))).or_insert(Edge {
                first: index,
                last: index,
                balance: direction,
                count: 1,
            });
            if edge.last == index {
                continue;
            }
            let left = root(parents, edge.first);
            let right = root(parents, index);
            parents[left.max(right)] = left.min(right);
            edge.balance += direction;
            edge.last = index;
            edge.count += 1;
        }
    }
    for i in 0..parents.len() {
        parents[i] = root(parents, i);
    }
    edges
}

pub(crate) fn closed_solid(mesh: &Mesh) -> bool {
    let mut parents: Vec<_> = (0..mesh.faces.len()).collect();
    let edges = topology(mesh, &mut parents);
    !edges.is_empty()
        && edges
            .values()
            .all(|edge| edge.count == 2 && edge.balance == 0)
}

#[derive(Default)]
struct Component {
    invalid: bool,
    volume: f64,
    correction: f64,
    magnitude: f64,
}

impl Component {
    fn accumulate(&mut self, p: [Vertex; 4], n: usize, pivot: Vertex) {
        let a = sub(p[0], pivot);
        for i in 1..n - 1 {
            let b = sub(p[i], pivot);
            let c = sub(p[i + 1], pivot);
            let volume = dot(a, cross(b, c)) / 6.;
            self.magnitude += volume.abs();
            let adjusted = volume - self.correction;
            let sum = self.volume + adjusted;
            self.correction = (sum - self.volume) - adjusted;
            self.volume = sum;
        }
    }
}

fn inspect(mesh: &Mesh, id: usize, size: [u32; 2], samples: &mut Samples) -> Result<Metrics> {
    ensure!(!mesh.faces.is_empty(), "Mesh {} has no faces", mesh.name);
    let mut stats = Metrics {
        vertices: mesh.vertices.len(),
        faces: mesh.faces.len(),
        ..Metrics::default()
    };
    for &p in &mesh.vertices {
        stats.include(p);
    }
    let mut parents: Vec<_> = (0..mesh.faces.len()).collect();
    let edges = topology(mesh, &mut parents);
    stats.edges = edges.len();
    let mut groups = BTreeMap::<usize, Component>::new();
    for (i, face) in mesh.faces.iter().enumerate() {
        let n = face.indices.len();
        let p = corners(mesh, face)?;
        let first = parents[i];
        let group = groups.entry(first).or_default();
        let pivot = mesh.vertices[mesh.faces[first].indices[0]];
        stats.triangles += usize::from(n == 3);
        stats.quads += usize::from(n == 4);
        if normal(p, n).is_none() {
            stats.degenerate_faces += 1;
            group.invalid = true;
            samples.record(id, "degenerate_face", || json!({"face":i}));
        }
        group.accumulate(p, n, pivot);
        let uv = std::array::from_fn(|j| {
            let [u, v] = face.uv[j % n];
            [u, v, 0.]
        });
        if normal(uv, n).is_none() {
            stats.degenerate_uv += 1;
            samples.record(id, "degenerate_uv", || json!({"face":i,"uv":face.uv}));
        }
        if face.uv.iter().any(|pair| {
            pair.iter()
                .zip(size)
                .any(|(&c, max)| !c.is_finite() || c < -1e-8 || c > f64::from(max) + 1e-8)
        }) {
            stats.uv_out_of_bounds += 1;
            samples.record(id, "uv_out_of_bounds", || json!({"face":i,"uv":face.uv}));
        }
    }
    for ((a, b), edge) in edges {
        let kind = match edge.count {
            1 => {
                stats.open_edges += 1;
                "open_edge"
            }
            2 if edge.balance != 0 => {
                stats.inconsistent_edges += 1;
                "inconsistent_edge"
            }
            2 => continue,
            _ => {
                stats.non_manifold_edges += 1;
                "non_manifold_edge"
            }
        };
        groups.entry(parents[edge.first]).or_default().invalid = true;
        samples.record(
            id,
            kind,
            || json!({"edge":[a,b],"face":edge.first,"incidence":edge.count}),
        );
    }
    stats.components = groups.len();
    for (first, group) in groups {
        stats.signed_volume += group.volume;
        if group.invalid {
            continue;
        }
        let kind = if group.volume.abs() <= 64. * f64::EPSILON * group.magnitude {
            stats.zero_volume_components += 1;
            "zero_volume_component"
        } else if group.volume < 0. {
            stats.inverted_components += 1;
            "inverted_component"
        } else {
            continue;
        };
        samples.record(
            id,
            kind,
            || json!({"first_face":first,"signed_volume":group.volume}),
        );
    }
    Ok(stats)
}

fn object_name(raw: &str, names: &mut BTreeSet<String>) -> String {
    let mut name: String = raw
        .chars()
        .take(128)
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        name.push_str("mesh");
    }
    if !names.insert(name.clone()) {
        name.push_str(&format!("_{}", names.len()));
        while !names.insert(name.clone()) {
            name.push('_');
        }
    }
    name
}

fn write_obj(
    scene: &MeshScene,
    out: &mut impl Write,
    block: Option<&str>,
) -> Result<(usize, usize)> {
    let (width, height) = scene.texture.dimensions();
    let mut names = BTreeSet::new();
    let (mut vertices, mut uvs, mut faces) = (0, 0, 0);
    let unit = if block.is_some() { 16. } else { 1. };
    writeln!(out, "mtllib {}.mtl", block.unwrap_or("model"))?;
    for mesh in &scene.meshes {
        writeln!(out, "o {}", object_name(&mesh.name, &mut names))?;
        for [x, y, z] in &mesh.vertices {
            writeln!(out, "v {} {} {}", x / unit, y / unit, z / unit)?;
        }
        writeln!(out, "usemtl atlas\ns off")?;
        for (i, face) in mesh.faces.iter().enumerate() {
            let p = corners(mesh, face)?;
            let [nx, ny, nz] = normal(p, face.indices.len())
                .with_context(|| format!("Degenerate face {i} in mesh {}", mesh.name))?;
            for &[u, v] in &face.uv {
                writeln!(
                    out,
                    "vt {} {}",
                    u / f64::from(width),
                    1. - v / f64::from(height)
                )?;
            }
            writeln!(out, "vn {nx} {ny} {nz}")?;
            write!(out, "f")?;
            for (j, &index) in face.indices.iter().enumerate() {
                write!(
                    out,
                    " {}/{}/{}",
                    vertices + index + 1,
                    uvs + j + 1,
                    faces + 1
                )?;
            }
            writeln!(out)?;
            faces += 1;
            uvs += face.uv.len();
        }
        vertices += mesh.vertices.len();
    }
    out.flush()?;
    Ok((vertices, faces))
}

fn block_paths(id: &str) -> Result<(&str, &str)> {
    let (namespace, name) = id.split_once(':').context("Expected namespace:name")?;
    for (part, max) in [(namespace, 64), (name, 96)] {
        ensure!(
            (1..=max).contains(&part.len())
                && part.bytes().enumerate().all(|(i, c)| {
                    c.is_ascii_lowercase()
                        || c.is_ascii_digit()
                        || c == b'_'
                        || (i > 0 && matches!(c, b'.' | b'-'))
                }),
            "Expected a simple lowercase block ID"
        );
    }
    Ok((namespace, name))
}

impl App {
    pub(crate) fn mesh_check(&self, args: &Value) -> Result<Value> {
        let limit = args
            .get("limit")
            .map_or(Some(20), Value::as_u64)
            .context("Expected integer limit")?;
        ensure!((1..=100).contains(&limit), "Use limit 1..100");
        let scene = read_scene(self, args)?;
        ensure!(!scene.meshes.is_empty(), "Expected at least one mesh");
        let size = [scene.texture.width(), scene.texture.height()];
        let mut samples = Samples {
            limit: limit as usize,
            issues: Vec::new(),
        };
        let mut total = Metrics::default();
        let mut details = Vec::new();
        for (index, mesh) in scene.meshes.iter().enumerate() {
            let stats = inspect(mesh, index, size, &mut samples)?;
            total.merge(&stats);
            let mut detail = stats.report()?;
            detail["index"] = json!(index);
            detail["name"] = json!(mesh.name);
            details.push(detail);
        }
        let mut report = total.report()?;
        report["meshes"] = json!(scene.meshes.len());
        report["texture_size"] = json!(size);
        report["emission"] = json!(scene.emission.is_some());
        report["details"] = Value::Array(details);
        report["truncated"] = json!(report["issue_count"].as_u64().unwrap_or(0) > limit);
        report["issues"] = Value::Array(samples.issues);
        Ok(report)
    }

    fn export_block(&self, id: &str, scene: &MeshScene, out: &str) -> Result<Value> {
        let (namespace, name) = block_paths(id)?;
        ensure!(
            scene.emission.is_none(),
            "Use a combined texture for neoforge_block"
        );
        let dest = self.path(out, &[], true)?;
        ensure!(
            !dest.exists(),
            "Output already exists. Choose a new folder."
        );
        let temp = tempfile::tempdir_in(dest.parent().context("Expected folder parent")?)?;
        let assets = format!("assets/{namespace}");
        let base = temp.path().join(&assets);
        for path in [
            "blockstates",
            "models/block",
            "models/item",
            "textures/block",
        ] {
            fs::create_dir_all(base.join(path))?;
        }
        let path = format!("models/block/{name}");
        let (vertices, faces) = write_obj(
            scene,
            &mut BufWriter::new(File::create_new(base.join(format!("{path}.obj")))?),
            Some(name),
        )?;
        let atlas = format!("{namespace}:block/{name}");
        fs::write(
            base.join(format!("{path}.mtl")),
            format!("newmtl atlas\nKa 0 0 0\nKd 1 1 1\nmap_Kd {atlas}\n"),
        )?;
        scene
            .texture
            .save(base.join(format!("textures/block/{name}.png")))?;
        let block = json!({"parent":"minecraft:block/block","loader":"neoforge:obj",
            "model":format!("{namespace}:{path}.obj"),"flip_v":true,"automatic_culling":false,
            "textures":{"particle":atlas,"atlas":atlas}});
        let item = json!({"parent":atlas});
        let state = json!({"variants":{"":{"model":atlas}}});
        fs::write(base.join(format!("{path}.json")), json_bytes(&block)?)?;
        fs::write(
            base.join(format!("models/item/{name}.json")),
            json_bytes(&item)?,
        )?;
        fs::write(
            base.join(format!("blockstates/{name}.json")),
            json_bytes(&state)?,
        )?;
        let files = [
            format!("{path}.obj"),
            format!("{path}.mtl"),
            format!("textures/block/{name}.png"),
            format!("{path}.json"),
            format!("models/item/{name}.json"),
            format!("blockstates/{name}.json"),
        ]
        .map(|p| format!("{out}/{assets}/{p}"));
        let mut report = self.finish_folder(temp, &dest, files.to_vec())?;
        for (field, file) in ["obj", "mtl", "texture", "block", "item", "blockstate"]
            .into_iter()
            .zip(files)
        {
            report[field] = json!(file);
        }
        report["identifier"] = json!(id);
        report["meshes"] = json!(scene.meshes.len());
        report["vertices"] = json!(vertices);
        report["faces"] = json!(faces);
        report["emission"] = Value::Null;
        Ok(report)
    }

    pub(crate) fn mesh_export(&self, args: &Value) -> Result<Value> {
        let out = text(args, "out")?.trim_end_matches('/');
        let scene = read_scene(self, args)?;
        if args.get("neoforge_block").is_some() {
            return self.export_block(text(args, "neoforge_block")?, &scene, out);
        }
        let dest = self.path(out, &[], true)?;
        ensure!(
            !dest.exists(),
            "Output already exists. Choose a new folder."
        );
        let temp = tempfile::tempdir_in(dest.parent().context("Expected folder parent")?)?;
        let dir = temp.path();
        let (vertices, faces) = write_obj(
            &scene,
            &mut BufWriter::new(File::create_new(dir.join("model.obj"))?),
            None,
        )?;
        let mut material = String::from(
            "newmtl atlas\nKa 0 0 0\nKd 1 1 1\nKs 0 0 0\nd 1\nillum 1\nmap_Kd texture.png\n",
        );
        scene.texture.save(dir.join("texture.png"))?;
        let mut files = vec![
            format!("{out}/model.obj"),
            format!("{out}/model.mtl"),
            format!("{out}/texture.png"),
        ];
        if let Some(image) = &scene.emission {
            image.save(dir.join("emission.png"))?;
            material.push_str("Ke 1 1 1\nmap_Ke emission.png\n");
            files.push(format!("{out}/emission.png"));
        }
        fs::write(dir.join("model.mtl"), material)?;
        let mut report = self.finish_folder(temp, &dest, files)?;
        report["meshes"] = json!(scene.meshes.len());
        report["vertices"] = json!(vertices);
        report["faces"] = json!(faces);
        report["obj"] = report["files"][0].clone();
        report["mtl"] = report["files"][1].clone();
        report["texture"] = report["files"][2].clone();
        report["emission"] = report["files"][3].clone();
        Ok(report)
    }
}

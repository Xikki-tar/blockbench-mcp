mod mesh_build;
pub(crate) mod mesh_check;
pub(crate) mod mesh_movie;
pub(crate) mod mesh_render;

use crate::{
    App,
    scene::{Scene, Transform, Vertex},
    storage::text,
    texture,
    uv::{self, vector},
};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone)]
pub(crate) struct Face {
    pub indices: Vec<usize>,
    pub uv: Vec<[f64; 2]>,
}

#[derive(Clone)]
pub(crate) struct Mesh {
    pub name: String,
    pub vertices: Vec<Vertex>,
    pub faces: Vec<Face>,
}

#[derive(Clone)]
pub(crate) struct MeshScene {
    pub meshes: Vec<Mesh>,
    pub texture: RgbaImage,
    pub emission: Option<RgbaImage>,
}

struct Motion {
    rig: Scene,
    owners: Vec<usize>,
}

pub(crate) struct MotionScene {
    rest: MeshScene,
    motion: Option<Motion>,
}

impl MotionScene {
    pub(crate) fn read(app: &App, args: &Value) -> Result<Self> {
        if args.get("animation").is_some() {
            return load_project(app, args, Some(text(args, "animation")?));
        }
        Ok(Self {
            rest: read_scene(app, args)?,
            motion: None,
        })
    }

    pub(crate) fn duration(&self) -> Option<f64> {
        self.motion.as_ref()?.rig.duration
    }

    pub(crate) fn mesh_count(&self) -> usize {
        self.rest.meshes.len()
    }

    pub(crate) fn pose(&self, time: f64) -> Result<Cow<'_, MeshScene>> {
        let Some(motion) = &self.motion else {
            ensure!(time == 0., "A nonzero mesh time requires an animation");
            return Ok(Cow::Borrowed(&self.rest));
        };
        let poses = motion.rig.pose(time)?;
        let mut scene = self.rest.clone();
        for (mesh, &owner) in scene.meshes.iter_mut().zip(&motion.owners) {
            let pose = poses[owner];
            for point in &mut mesh.vertices {
                *point = pose.apply(*point);
                ensure!(
                    point.iter().all(|n| n.abs() < 1e6),
                    "Invalid animated position in {}",
                    mesh.name
                );
            }
            if pose.mirrored() {
                for face in &mut mesh.faces {
                    face.indices[1..].reverse();
                    face.uv[1..].reverse();
                }
            }
        }
        Ok(Cow::Owned(scene))
    }
}

fn transform(node: &Value, parent: Transform, local: bool) -> Result<Transform> {
    let point = node
        .get("origin")
        .map(vector)
        .transpose()?
        .unwrap_or([0.; 3]);
    let angle = node
        .get("rotation")
        .map(vector)
        .transpose()?
        .unwrap_or([0.; 3]);
    let (pivot, shift) = if local {
        ([0.; 3], point)
    } else {
        (point, [0.; 3])
    };
    Ok(parent.compose(Transform::at(pivot, shift, angle, [1.; 3])))
}

fn hierarchy(doc: &Value) -> Result<BTreeMap<&str, (Transform, bool)>> {
    let unit = Transform::at([0.; 3], [0.; 3], [0.; 3], [1.; 3]);
    let mut groups = BTreeMap::new();
    if let Some(list) = doc.get("groups") {
        for node in list.as_array().context("Expected group array")? {
            let uid = text(node, "uuid")?;
            ensure!(
                groups.len() < 8192 && groups.insert(uid, node).is_none(),
                "Duplicate or excessive groups"
            );
        }
    }
    let mut owners = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut tasks = vec![(&doc["outliner"], unit, true)];
    while let Some((items, parent, visible)) = tasks.pop() {
        for item in items
            .as_array()
            .context("Missing or invalid BBModel outliner")?
        {
            if let Some(uid) = item.as_str() {
                ensure!(
                    owners.len() < 8192 && owners.insert(uid, (parent, visible)).is_none(),
                    "Duplicate or excessive mesh references"
                );
                continue;
            }
            let uid = text(item, "uuid")?;
            ensure!(
                seen.len() < 8192 && seen.insert(uid),
                "Duplicate or excessive groups in outliner"
            );
            let group = groups.get(uid).copied().unwrap_or(item);
            ensure!(group["name"].is_string(), "Unknown mesh group {uid}");
            tasks.push((
                &item["children"],
                transform(group, parent, false)?,
                visible && group["visibility"] != false,
            ));
        }
    }
    Ok(owners)
}

fn parse_mesh(node: &Value, parent: Transform, scale: [f64; 2], atlas: &Value) -> Result<Mesh> {
    let name = text(node, "name")?.to_owned();
    let pose = transform(node, parent, true)?;
    let mut ids = BTreeMap::new();
    let mut vertices = Vec::new();
    for (key, coords) in node["vertices"]
        .as_object()
        .context("Expected mesh vertex map")?
    {
        let v = pose.apply(vector(coords)?);
        ensure!(
            v.iter().all(|n| n.is_finite() && n.abs() < 1e6),
            "Invalid world position in {name}"
        );
        ids.insert(key.as_str(), vertices.len());
        vertices.push(v);
    }
    let mut faces = Vec::new();
    for (key, polygon) in node["faces"]
        .as_object()
        .context("Expected mesh face map")?
    {
        let corners = polygon["vertices"]
            .as_array()
            .context("Missing mesh face vertices")?;
        ensure!(
            (3..=4).contains(&corners.len()),
            "{name}/{key} must have three or four corners"
        );
        let texture = &polygon["texture"];
        ensure!(
            texture == 0 || (texture.is_string() && texture == &atlas["uuid"]),
            "Expected a single assigned texture at {name}/{key}"
        );
        let mut face = Face {
            indices: Vec::with_capacity(corners.len()),
            uv: Vec::with_capacity(corners.len()),
        };
        for corner in corners {
            let id = corner.as_str().context("Invalid vertex key")?;
            face.indices.push(
                *ids.get(id)
                    .with_context(|| format!("Unknown vertex {id} in {name}/{key}"))?,
            );
            let [u, v] = vector(&polygon["uv"][id])
                .with_context(|| format!("Invalid UV at {name}/{key}/{id}"))?;
            face.uv.push([u * scale[0], v * scale[1]]);
        }
        faces.push(face);
    }
    ensure!(
        !vertices.is_empty() && !faces.is_empty(),
        "Empty mesh {name}"
    );
    Ok(Mesh {
        name,
        vertices,
        faces,
    })
}

fn parse_cube(
    node: &mut Value,
    parent: Transform,
    scale: [f64; 2],
    atlas: &Value,
    box_uv: bool,
) -> Result<Option<Mesh>> {
    let name = node["name"].as_str().unwrap_or("cube").to_owned();
    ensure!(name.len() <= 1024, "Cube name exceeds 1024 bytes");
    let sides = node["faces"]
        .as_object_mut()
        .context("Expected per-face UV on a Free cube")?;
    sides.retain(|_, face| !face.get("texture").is_some_and(Value::is_null));
    if sides.is_empty() {
        return Ok(None);
    }
    for (side, face) in sides {
        ensure!(
            uv::NAMES.contains(&side.as_str()),
            "Unknown side {name}/{side}"
        );
        let texture = &face["texture"];
        ensure!(
            texture == 0 || (texture.is_string() && texture == &atlas["uuid"]),
            "Expected a single assigned texture at {name}/{side}"
        );
        ensure!(face.get("uv").is_some(), "Missing UV at {name}/{side}");
    }
    ensure!(
        node.get("box_uv").map_or(Some(box_uv), Value::as_bool) == Some(false),
        "Use per-face UV instead of box UV on {name}"
    );
    ensure!(
        node.get("stretch")
            .map(vector::<3>)
            .transpose()?
            .unwrap_or_default()
            == [0.; 3]
            && node["rescale"] != true,
        "Stretch and rescale are unsupported on {name}"
    );
    let low = vector::<3>(&node["from"])?;
    let high = vector::<3>(&node["to"])?;
    let inflate = node
        .get("inflate")
        .map_or(Some(0.), Value::as_f64)
        .context("Invalid inflate")?;
    ensure!(
        inflate.abs() < 1e6
            && (0..3).all(|i| high[i] >= low[i] && high[i] - low[i] + 2. * inflate >= 0.),
        "Invalid cube size on {name}"
    );
    let pose = transform(node, parent, false)?;
    let mut vertices = Vec::with_capacity(8);
    let mut slots = [None; 8];
    let mut faces = Vec::with_capacity(6);
    for panel in uv::read_cube(node, &name, false)? {
        let indices = uv::VERTS[panel.side].map(|corner| {
            *slots[usize::from(corner)].get_or_insert_with(|| {
                let point = std::array::from_fn(|i| {
                    if corner & (4 >> i) == 0 {
                        low[i] - inflate
                    } else {
                        high[i] + inflate
                    }
                });
                vertices.push(pose.apply(point));
                vertices.len() - 1
            })
        });
        faces.push(Face {
            indices: indices.into(),
            uv: panel.uv.map(|[u, v]| [u * scale[0], v * scale[1]]).into(),
        });
    }
    ensure!(
        vertices.iter().flatten().all(|v| v.abs() < 1e6),
        "Invalid world position in {name}"
    );
    Ok(Some(Mesh {
        name,
        vertices,
        faces,
    }))
}

pub(crate) fn read_scene(app: &App, args: &Value) -> Result<MeshScene> {
    Ok(load_project(app, args, None)?.rest)
}

fn load_project(app: &App, args: &Value, animation: Option<&str>) -> Result<MotionScene> {
    let mut doc = app.read_json(text(args, "source")?)?;
    ensure!(
        doc["meta"]["model_format"] == "free",
        "Use a Blockbench Free project with meshes or per-face cubes"
    );
    let mut elements = doc["elements"].take();
    let box_uv = doc["meta"]["box_uv"] == true;
    let [atlas] = doc["textures"]
        .as_array()
        .context("Missing project textures")?
        .as_slice()
    else {
        anyhow::bail!("Mesh tools require one texture atlas")
    };
    let load_png = |path| texture::decode(&app.read(path, &["png"])?);
    let texture = match args["texture"].as_str() {
        Some(file) => load_png(file)?,
        None => texture::from_b64(text(atlas, "source")?)?,
    };
    let emission = args["emission"].as_str().map(load_png).transpose()?;
    ensure!(
        emission
            .as_ref()
            .is_none_or(|m| m.dimensions() == texture.dimensions()),
        "Emission and texture sizes differ"
    );
    let width = atlas
        .get("uv_width")
        .unwrap_or(&doc["resolution"]["width"])
        .as_f64()
        .context("Missing UV width")?;
    let height = atlas
        .get("uv_height")
        .unwrap_or(&doc["resolution"]["height"])
        .as_f64()
        .context("Missing UV height")?;
    ensure!(
        [width, height].iter().all(|v| (0.001..=1e6).contains(v)),
        "Invalid UV dimensions"
    );
    let scale = [
        texture.width() as f64 / width,
        texture.height() as f64 / height,
    ];
    let mut fixed = BTreeMap::new();
    let mut animated = BTreeMap::new();
    let mut motion = if let Some(name) = animation {
        let (rig, owners) = Scene::project_rig(&doc, name)?;
        animated = owners;
        Some(Motion {
            rig,
            owners: Vec::new(),
        })
    } else {
        fixed = hierarchy(&doc)?;
        None
    };
    let identity = Transform::at([0.; 3], [0.; 3], [0.; 3], [1.; 3]);
    let mut meshes = Vec::new();
    let (mut vertex_count, mut face_count) = (0, 0);
    let mut reserve = |vertices: usize, faces: usize| -> Result<()> {
        vertex_count += vertices;
        face_count += faces;
        ensure!(
            vertex_count <= 65536 && face_count <= 65536,
            "Mesh vertex or face limit exceeded"
        );
        Ok(())
    };
    for node in elements
        .as_array_mut()
        .context("Missing project elements")?
    {
        let uid = text(node, "uuid")?;
        let (parent, visible, owner) = if motion.is_some() {
            animated
                .remove(uid)
                .map(|(index, visible)| (identity, visible, index))
        } else {
            fixed.remove(uid).map(|(pose, visible)| (pose, visible, 0))
        }
        .context("Mesh missing or duplicated in outliner")?;
        if !visible || node["visibility"] == false {
            continue;
        }
        let mesh = match node["type"].as_str() {
            Some("mesh") => {
                reserve(
                    node["vertices"].as_object().map_or(0, |v| v.len()),
                    node["faces"].as_object().map_or(0, |v| v.len()),
                )?;
                parse_mesh(node, parent, scale, atlas)?
            }
            Some("cube") => {
                let Some(cube) = parse_cube(node, parent, scale, atlas, box_uv)? else {
                    continue;
                };
                reserve(cube.vertices.len(), cube.faces.len())?;
                cube
            }
            _ => anyhow::bail!(
                "Only meshes and per-face cubes are supported. Hide other elements first."
            ),
        };
        meshes.push(mesh);
        if let Some(motion) = &mut motion {
            motion.owners.push(owner);
        }
    }
    ensure!(
        fixed.is_empty() && animated.is_empty(),
        "Dangling mesh references in outliner"
    );
    ensure!(!meshes.is_empty(), "No visible meshes or cube faces");
    Ok(MotionScene {
        rest: MeshScene {
            meshes,
            texture,
            emission,
        },
        motion,
    })
}

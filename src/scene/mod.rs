use crate::{
    App,
    animation::animation_check::sample_vector,
    storage::{model_format, text},
    uv::{self, vector},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod project;

pub(crate) type Vertex = [f64; 3];

pub(crate) fn add(a: Vertex, b: Vertex) -> Vertex {
    std::array::from_fn(|i| a[i] + b[i])
}
pub(crate) fn sub(a: Vertex, b: Vertex) -> Vertex {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(crate) fn dot(a: Vertex, b: Vertex) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: Vertex, b: Vertex) -> Vertex {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[derive(Clone, Copy)]
pub(crate) struct Transform {
    axis: [Vertex; 3],
    shift: Vertex,
}

impl Transform {
    pub(crate) fn mirrored(&self) -> bool {
        dot(cross(self.axis[0], self.axis[1]), self.axis[2]) < 0.
    }
    pub(crate) fn apply(&self, p: Vertex) -> Vertex {
        std::array::from_fn(|i| dot(self.axis[i], p) + self.shift[i])
    }
    pub(crate) fn compose(&self, local: Self) -> Self {
        let axis = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                self.axis[i][0] * local.axis[0][j]
                    + self.axis[i][1] * local.axis[1][j]
                    + self.axis[i][2] * local.axis[2][j]
            })
        });
        Self {
            axis,
            shift: self.apply(local.shift),
        }
    }
    pub(crate) fn at(pivot: Vertex, position: Vertex, angle: Vertex, scale: Vertex) -> Self {
        let [(sx, cx), (sy, cy), (sz, cz)] = angle.map(|v| v.to_radians().sin_cos());
        let mut axis = [
            [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
            [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
            [-sy, cy * sx, cy * cx],
        ];
        for row in &mut axis {
            for j in 0..3 {
                row[j] *= scale[j];
            }
        }
        let shift = sub(add(pivot, position), axis.map(|row| dot(row, pivot)));
        Self { axis, shift }
    }
}

struct Key {
    time: f64,
    value: Vertex,
    hold: bool,
}
#[derive(Default)]
struct Track(Vec<Key>);
impl Track {
    fn read(channel: &str, raw: &Value) -> Result<Self> {
        let mut keys = vec![];
        let mut insert = |time: f64, entry: &Value| -> Result<()> {
            ensure!((0.0..=1000.).contains(&time), "Key time outside 0..1000");
            let value = sample_vector(entry, channel)
                .context("Expected numeric vector or uniform scale")?;
            ensure!(
                value.iter().all(|n| n.is_finite() && n.abs() < 1e6),
                "Invalid key vector"
            );
            let mut hold = false;
            for field in ["easing", "lerp_mode"] {
                match entry.get(field).and_then(Value::as_str) {
                    None | Some("linear") => (),
                    Some("step") => hold = true,
                    Some(mode) => bail!("Unsupported offline interpolation: {mode}"),
                }
            }
            keys.push(Key { time, value, hold });
            Ok(())
        };
        if raw.is_object() && raw.get("vector").is_none() {
            for (key, value) in raw.as_object().unwrap() {
                insert(key.parse().context("Expected numeric key time")?, value)?;
            }
        } else {
            insert(0., raw)?;
        }
        keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        ensure!(
            !keys.is_empty() && keys.windows(2).all(|pair| pair[0].time < pair[1].time),
            "Empty or duplicate key times"
        );
        Ok(Self(keys))
    }
    fn sample(&self, time: f64, default: Vertex) -> Vertex {
        let keys = &self.0;
        if keys.is_empty() {
            return default;
        }
        let idx = keys.partition_point(|key| key.time <= time);
        if idx == 0 {
            return keys[0].value;
        }
        let from = &keys[idx - 1];
        if idx == keys.len() || from.hold {
            return from.value;
        }
        let to = &keys[idx];
        let fraction = (time - from.time) / (to.time - from.time);
        std::array::from_fn(|i| from.value[i] + fraction * (to.value[i] - from.value[i]))
    }
}

#[derive(Default)]
struct Bone {
    parent: Option<usize>,
    pivot: Vertex,
    angle: Vertex,
    position: Track,
    rotation: Track,
    scale: Track,
}
pub(crate) struct Cube {
    pub(crate) bone: String,
    pub(crate) name: String,
    pub(crate) index: usize,
    pub(crate) faces: [bool; 6],
    pub(crate) panels: Vec<uv::Face>,
    pub(crate) path: String,
    pub(crate) box_uv: bool,
    pub(crate) shade: bool,
    pub(crate) owner: usize,
    pub(crate) points: [Vertex; 8],
}
pub(crate) struct Scene {
    pub(crate) cubes: Vec<Cube>,
    pub(crate) duration: Option<f64>,
    pub(crate) animated: bool,
    pub(crate) sheet: Option<[f64; 2]>,
    pub(crate) embedded: Option<String>,
    pub(crate) ids: BTreeMap<String, usize>,
    pub(crate) format: &'static str,
    pub(crate) animation: Option<String>,
    bones: Vec<Bone>,
    order: Vec<usize>,
    textures: BTreeSet<String>,
    clay: bool,
}
fn named(value: &Value) -> Result<&str> {
    let name = text(value, "name")?;
    ensure!(name.len() <= 1024, "Name exceeds 1024 bytes");
    Ok(name)
}
fn basis(cube: &Value, project: bool) -> Result<[Vertex; 8]> {
    let low = vector::<3>(&cube["from"])?;
    let high = vector::<3>(&cube["to"])?;
    let inflate = cube
        .get("inflate")
        .map(|v| v.as_f64().context("Expected numeric inflate"))
        .transpose()?
        .unwrap_or(0.);
    ensure!(
        inflate.abs() < 1e6
            && (0..3).all(|i| high[i] >= low[i] && high[i] - low[i] + 2. * inflate >= 0.),
        "Invalid cube size"
    );
    let mut pivot = [0.; 3];
    let mut scale = [1.; 3];
    let mut angle = [0.; 3];
    if project {
        if let Some(v) = cube.get("origin") {
            pivot = vector(v)?;
        }
        if let Some(v) = cube.get("rotation") {
            angle = vector(v)?;
        }
    } else if let Some(r) = cube.get("rotation") {
        pivot = vector(&r["origin"])?;
        let axis = match text(r, "axis")? {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => bail!("Invalid rotation axis"),
        };
        angle[axis] = r["angle"]
            .as_f64()
            .filter(|n| n.abs() <= 360.)
            .context("Invalid Java element rotation")?;
        if r["rescale"] == true {
            let factor = angle[axis].to_radians().cos().abs();
            ensure!(factor > 1e-6, "Invalid Java rotation for rescale");
            scale = [1. / factor; 3];
            scale[axis] = 1.;
        }
    }
    let rotation = Transform::at(pivot, [0.; 3], angle, scale);
    Ok(std::array::from_fn(|i| {
        rotation.apply(std::array::from_fn(|j| {
            if i & (4 >> j) != 0 {
                high[j] + inflate
            } else {
                low[j] - inflate
            }
        }))
    }))
}
impl Scene {
    pub(crate) fn pivot(&self, bone_id: usize) -> Vertex {
        self.bones[bone_id].pivot
    }
    fn new(format: &'static str, clay: bool) -> Self {
        Self {
            cubes: vec![],
            bones: vec![],
            order: vec![],
            ids: BTreeMap::new(),
            duration: None,
            animated: false,
            animation: None,
            sheet: None,
            embedded: None,
            format,
            clay,
            textures: BTreeSet::new(),
        }
    }
    fn push_bone(&mut self, name: &str, pivot: Vertex, angle: Vertex) -> Result<usize> {
        let index = self.bones.len();
        ensure!(
            index < 8192 && self.ids.insert(name.to_owned(), index).is_none(),
            "Duplicate or excessive bones: {name}"
        );
        self.bones.push(Bone {
            pivot,
            angle,
            ..Bone::default()
        });
        Ok(index)
    }
    fn push_cube(
        &mut self,
        cube: &mut Value,
        bone: &str,
        index: usize,
        path: String,
        mirrored: bool,
    ) -> Result<()> {
        ensure!(
            cube.is_object() && self.cubes.len() < 8192,
            "Expected at most 8192 cubes"
        );
        let geo = self.format == "geckolib";
        let project = self.format == "bbmodel";
        let box_uv = geo && cube["uv"].is_array() || project && cube["box_uv"] == true;
        let points = if geo {
            if cube["uv"].is_array() {
                let size = vector(&cube["size"])?;
                let mirror = cube["mirror"].as_bool().unwrap_or(mirrored);
                uv::box_faces(cube, size, mirror)?;
            }
            uv::cube_vertices(cube)?
        } else {
            basis(cube, project)?
        };
        let field = if geo { "uv" } else { "faces" };
        let mut faces = [cube.get(field).is_none(); 6];
        if !geo
            && (project || self.clay)
            && let Some(map) = cube.get_mut("faces").and_then(Value::as_object_mut)
        {
            map.retain(|_, face| !face.get("texture").is_some_and(Value::is_null));
            if self.clay {
                for (i, key) in uv::NAMES.iter().enumerate() {
                    if let Some(face) = map.get(*key)
                        && face.is_object()
                        && face.get("texture").is_none_or(|v| v == false)
                    {
                        faces[i] = true;
                        map.remove(*key);
                    }
                }
            }
            ensure!(
                !project || map.values().all(|face| face.get("uv").is_some()),
                "Missing BBModel face UV at {path}"
            );
        }
        let panels = if cube.get(field).is_some() {
            uv::read_cube(cube, &path, geo)?
        } else {
            vec![]
        };
        for panel in &panels {
            faces[panel.side] = true;
            if !geo && let Some(tex) = cube["faces"][uv::NAMES[panel.side]].get("texture") {
                ensure!(tex.is_string() || tex.is_u64(), "Invalid face texture");
                ensure!(
                    tex.as_str().is_none_or(|s| s.len() <= 1024),
                    "Texture reference too long"
                );
                self.textures.insert(tex.to_string());
            }
        }
        let name = cube["name"].as_str().unwrap_or_default();
        ensure!(name.len() <= 1024, "Cube name exceeds 1024 bytes");
        self.cubes.push(Cube {
            box_uv,
            points,
            panels,
            faces,
            owner: self.ids[bone],
            index,
            bone: bone.to_owned(),
            name: name.to_owned(),
            path,
            shade: cube["shade"] != false,
        });
        Ok(())
    }
    fn geometry(&mut self, doc: &mut Value) -> Result<()> {
        let list = doc["minecraft:geometry"]
            .as_array_mut()
            .context("Expected geometry")?;
        ensure!(list.len() == 1, "Supply exactly one geometry");
        let geometry = &mut list[0];
        let d = &geometry["description"];
        if let (Some(w), Some(h)) = (d["texture_width"].as_f64(), d["texture_height"].as_f64()) {
            self.sheet = Some([w, h]);
        }
        let bones = geometry
            .get_mut("bones")
            .and_then(Value::as_array_mut)
            .context("Expected bones")?;
        for bone in bones.iter() {
            let [x, y, z] = bone
                .get("pivot")
                .map(vector)
                .transpose()?
                .unwrap_or([0.; 3]);
            let angle = bone
                .get("rotation")
                .map(vector)
                .transpose()?
                .unwrap_or([0.; 3]);
            ensure!(
                bone["reset"] != true && bone.get("poly_mesh").is_none(),
                "Unsupported bone geometry"
            );
            self.push_bone(named(bone)?, [-x, y, z], angle)?;
        }
        for (i, bone) in bones.iter_mut().enumerate() {
            let name = named(bone)?.to_owned();
            if bone.get("parent").is_some() {
                let parent = text(bone, "parent")?;
                self.bones[i].parent = Some(
                    *self
                        .ids
                        .get(parent)
                        .with_context(|| format!("Missing parent of {name}"))?,
                );
            }
            let mirrored = bone["mirror"] == true;
            if let Some(cubes) = bone.get_mut("cubes") {
                for (j, c) in cubes
                    .as_array_mut()
                    .context("Invalid cubes")?
                    .iter_mut()
                    .enumerate()
                {
                    let path = format!("/minecraft:geometry/0/bones/{i}/cubes/{j}");
                    self.push_cube(c, &name, j, path, mirrored)
                        .with_context(|| format!("Invalid cube {j} on {name}"))?;
                }
            }
        }
        Ok(())
    }
    fn order(&mut self) -> Result<()> {
        let mut roots = VecDeque::new();
        let mut children = vec![vec![]; self.bones.len()];
        for (i, b) in self.bones.iter().enumerate() {
            if let Some(parent) = b.parent {
                children[parent].push(i);
            } else {
                roots.push_back(i);
            }
        }
        while let Some(node) = roots.pop_front() {
            self.order.push(node);
            roots.extend(children[node].iter().copied());
        }
        ensure!(self.order.len() == self.bones.len(), "Cyclic bone parents");
        Ok(())
    }
    fn set_animation(&mut self, doc: &Value, name: Option<&str>) -> Result<()> {
        let clips = doc["animations"]
            .as_object()
            .context("Expected animations JSON")?;
        let name = if let Some(name) = name {
            name
        } else {
            ensure!(clips.len() == 1, "Choose an animation by name");
            clips.keys().next().unwrap()
        };
        let clip = clips.get(name).context("Unknown animation")?;
        ensure!(name.len() <= 1024, "Animation name too long");
        ensure!(
            clip.get("anim_time_update").is_none(),
            "Only a numeric, unmodified timeline is supported"
        );
        let mut last: f64 = 0.;
        let mut count = 0;
        for (target, channels) in clip["bones"]
            .as_object()
            .context("Expected animation bones")?
        {
            let index = self
                .ids
                .get(target)
                .with_context(|| format!("Unknown animation target {target}"))?;
            let bone = &mut self.bones[*index];
            for (key, keys) in channels.as_object().context("Expected bone channels")? {
                let track = Track::read(key, keys)
                    .with_context(|| format!("Invalid channel {target}/{key}"))?;
                count += track.0.len();
                ensure!(count <= 300_000, "Too many keys");
                last = last.max(track.0.last().unwrap().time);
                match key.as_str() {
                    "rotation" => bone.rotation = track,
                    "position" => bone.position = track,
                    "scale" => bone.scale = track,
                    _ => bail!("Unsupported animation channel {key}"),
                }
            }
        }
        let length = clip
            .get("animation_length")
            .map(|v| v.as_f64().context("Expected numeric animation length"))
            .transpose()?
            .unwrap_or(last);
        ensure!(
            (0.0..=1000.).contains(&length) && length + 1e-6 >= last,
            "Invalid animation length"
        );
        self.animated = true;
        self.animation = Some(name.to_owned());
        self.duration = (length > 0.).then_some(length);
        Ok(())
    }
    pub(crate) fn check_time(&self, time: f64) -> Result<()> {
        ensure!(
            (0.0..=1000.).contains(&time)
                && (time == 0. || self.animated)
                && self.duration.is_none_or(|d| time <= d + 1e-8),
            "Time outside clip, supply a valid animation and time"
        );
        Ok(())
    }
    pub(crate) fn pose(&self, time: f64) -> Result<Vec<Transform>> {
        self.check_time(time)?;
        let mut poses = vec![
            Transform {
                axis: [[0.; 3]; 3],
                shift: [0.; 3]
            };
            self.bones.len()
        ];
        for &i in &self.order {
            let bone = &self.bones[i];
            let mut position = bone.position.sample(time, [0.; 3]);
            let mut angle = add(bone.angle, bone.rotation.sample(time, [0.; 3]));
            if self.format == "geckolib" {
                position[0] = -position[0];
                angle[0] = -angle[0];
                angle[1] = -angle[1];
            }
            let local = Transform::at(
                bone.pivot,
                position,
                angle,
                bone.scale.sample(time, [1.; 3]),
            );
            let pose = match bone.parent {
                Some(parent) => poses[parent].compose(local),
                None => local,
            };
            ensure!(
                pose.axis
                    .iter()
                    .flatten()
                    .chain(&pose.shift)
                    .all(|n| n.abs() <= 1e9),
                "Transform exceeds range"
            );
            poses[i] = pose;
        }
        Ok(poses)
    }
    pub(crate) fn world(&self, time: f64) -> Result<Vec<[Vertex; 8]>> {
        self.vertices(&self.pose(time)?)
    }
    pub(crate) fn vertices(&self, poses: &[Transform]) -> Result<Vec<[Vertex; 8]>> {
        self.cubes
            .iter()
            .map(|cube| {
                let points = cube.points.map(|p| poses[cube.owner].apply(p));
                ensure!(
                    points.iter().flatten().all(|n| n.abs() <= 1e9),
                    "World coordinates exceed range"
                );
                Ok(points)
            })
            .collect()
    }
    pub(crate) fn resolution(&self) -> Result<[f64; 2]> {
        let sheet = self
            .sheet
            .context("Supply texture_width and texture_height")?;
        ensure!(
            sheet.iter().all(|n| *n > 0. && *n <= 65536.),
            "Invalid UV resolution"
        );
        ensure!(self.textures.len() <= 1, "Use a single texture atlas");
        Ok(sheet)
    }
}
impl App {
    pub(crate) fn local_scene(&self, args: &Value) -> Result<Scene> {
        let doc = self.read_geometry(text(args, "source")?)?;
        self.scene_from(args, doc)
    }

    pub(crate) fn scene_from(&self, args: &Value, mut doc: Value) -> Result<Scene> {
        let mut scene = Scene::new(model_format(&doc)?, args.get("clay").is_some());
        let name = args["animation"].as_str();
        let file = args["animations"].as_str();
        match scene.format {
            "geckolib" => {
                scene.geometry(&mut doc)?;
                if let Some(path) = file {
                    scene.set_animation(&self.read_json(path)?, name)?;
                } else {
                    ensure!(name.is_none(), "Animation requires an animations file");
                }
            }
            "java" => {
                ensure!(file.is_none() && name.is_none(), "Java models are static");
                scene.push_bone("root", [0.; 3], [0.; 3])?;
                scene.sheet = Some([16.; 2]);
                for (i, cube) in doc["elements"]
                    .as_array_mut()
                    .context("Expected elements")?
                    .iter_mut()
                    .enumerate()
                {
                    scene.push_cube(cube, "root", i, format!("/elements/{i}"), false)?;
                }
            }
            "bbmodel" => {
                ensure!(file.is_none(), "Use the embedded BBModel animation");
                scene.project(&mut doc, name)?;
            }
            _ => bail!("Expected GeckoLib, Java or a cube BBModel"),
        }
        scene.order()?;
        ensure!(!scene.cubes.is_empty(), "Expected at least one cube");
        Ok(scene)
    }
}

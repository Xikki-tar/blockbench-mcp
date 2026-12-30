use crate::{App, animation::animation_sync::valid_label, storage::text, texture};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

struct ModelReport {
    limit: usize,
    count: usize,
    issues: Vec<Value>,
    cubes: usize,
    textured: bool,
}

fn map_size(app: &App, path: &Value) -> Result<Option<[u32; 2]>> {
    let Some(path) = path.as_str() else {
        return Ok(None);
    };
    let image = texture::decode(&app.read(path, &["png"])?)?;
    Ok(Some([image.width(), image.height()]))
}

impl ModelReport {
    fn record(&mut self, kind: &str, path: &str, detail: &str) {
        self.count += 1;
        if self.issues.len() < self.limit {
            self.issues.push(json!({"type":kind, "path":path, "detail":detail.chars().take(180).collect::<String>()}));
        }
    }

    fn vectors(&mut self, node: &Value, path: &str, fields: &[&str]) {
        for &field in fields {
            let Some(value) = node.get(field) else {
                continue;
            };
            let Some(vector) = value.as_array().filter(|v| {
                v.len() == 3 && v.iter().all(|n| n.as_f64().is_some_and(f64::is_finite))
            }) else {
                self.record("invalid_vector", path, field);
                continue;
            };
            if field == "size" {
                let values = vector.iter().filter_map(Value::as_f64);
                if values.clone().any(|d| d < 0.) || values.filter(|&d| d > 0.).count() < 2 {
                    self.record("invalid_size", path, field);
                }
            }
        }
    }

    fn index_bones<'a>(&mut self, bones: &'a [Value]) -> BTreeMap<&'a str, usize> {
        let mut names = BTreeMap::new();
        for (index, bone) in bones.iter().enumerate() {
            let path = format!("bones/{index}");
            let name = bone["name"].as_str().unwrap_or_default();
            if valid_label(name).is_err() {
                self.record("invalid_bone_name", &path, name);
            } else if names.insert(name, index).is_some() {
                self.record("duplicate_bone", &path, name);
            }
            self.vectors(bone, &path, &["pivot", "rotation", "bind_pose_rotation"]);
            let Some(items) = bone.get("cubes") else {
                continue;
            };
            let Some(cubes) = items.as_array() else {
                self.record("invalid_cubes", &path, "Expected an array");
                continue;
            };
            self.cubes += cubes.len();
            for (i, cube) in cubes.iter().enumerate() {
                let cube_path = format!("{path}/cubes/{i}");
                if !cube.is_object() {
                    self.record("invalid_cube", &cube_path, "Expected an object");
                    continue;
                }
                self.vectors(cube, &cube_path, &["origin", "size", "pivot", "rotation"]);
                if let Some(uv) = cube.get("uv") {
                    self.textured = true;
                    if let Some(faces) = uv.as_object() {
                        for face in faces.keys() {
                            if !matches!(
                                face.as_str(),
                                "west" | "east" | "north" | "south" | "up" | "down"
                            ) {
                                self.record("invalid_face", &cube_path, face);
                            }
                        }
                    }
                }
            }
        }
        names
    }

    fn parents(&mut self, bones: &[Value], names: &BTreeMap<&str, usize>) {
        let mut links = vec![None; bones.len()];
        for (index, bone) in bones.iter().enumerate() {
            let Some(parent) = bone.get("parent") else {
                continue;
            };
            let name = parent.as_str().unwrap_or_default();
            links[index] = names.get(name).copied();
            if links[index].is_none() {
                self.record("missing_parent", &format!("bones/{index}/parent"), name);
            }
        }
        let mut state = vec![0_u8; bones.len()];
        let mut chain = Vec::new();
        for start in 0..bones.len() {
            let mut cursor = Some(start);
            while let Some(index) = cursor {
                if state[index] == 1 {
                    self.record(
                        "parent_cycle",
                        &format!("bones/{index}/parent"),
                        bones[index]["name"].as_str().unwrap_or_default(),
                    );
                }
                if state[index] != 0 {
                    break;
                }
                state[index] = 1;
                chain.push(index);
                cursor = links[index];
            }
            for index in chain.drain(..) {
                state[index] = 2;
            }
        }
    }

    fn clip_links(&mut self, data: &Value, names: &BTreeMap<&str, usize>) -> usize {
        let Some(clips) = data["animations"].as_object() else {
            self.record("invalid_animations", "animations", "Expected an object");
            return 0;
        };
        for (name, clip) in clips {
            let path = format!("animations/{}", name.chars().take(160).collect::<String>());
            if valid_label(name).is_err() {
                self.record("invalid_animation_name", &path, name);
            }
            let Some(tracks) = clip["bones"].as_object() else {
                self.record("invalid_tracks", &path, "Expected a bones object");
                continue;
            };
            for (bone, track) in tracks {
                if !names.contains_key(bone.as_str()) {
                    self.record("missing_bone", &path, bone);
                }
                if !track.is_object() {
                    self.record("invalid_track", &path, bone);
                }
            }
        }
        clips.len()
    }

    fn resolution(&mut self, desc: &Value, texture: Option<[u32; 2]>) -> Option<[u32; 2]> {
        let mut size = texture.unwrap_or([16, 16]);
        let mut valid = true;
        for (i, key) in ["texture_width", "texture_height"].into_iter().enumerate() {
            let Some(value) = desc.get(key) else { continue };
            if let Some(n) = value
                .as_f64()
                .filter(|n| n.fract() == 0. && (1.0..=f64::from(texture::EDGE)).contains(n))
            {
                size[i] = n as u32;
            } else {
                self.record("invalid_resolution", "description", key);
                valid = false;
            }
        }
        if !valid {
            return None;
        }
        if let Some([w, h]) = texture
            && w * size[1] != h * size[0]
        {
            self.record(
                "texture_aspect",
                "texture",
                "Texture and UV aspect ratios differ",
            );
        }
        Some(size)
    }

    fn check_uv(&mut self, app: &App, mut model: Value, size: [u32; 2]) -> Value {
        if self.cubes > 8192 {
            self.record("uv_capacity", "uv", "UV audit supports at most 8192 cubes");
            return Value::Null;
        }
        let geometry = &mut model["minecraft:geometry"][0];
        geometry["description"] = json!({"texture_width":size[0],"texture_height":size[1]});
        for bone in geometry["bones"].as_array_mut().into_iter().flatten() {
            if let Some(cubes) = bone.get_mut("cubes").and_then(Value::as_array_mut) {
                for cube in cubes {
                    if cube.get("uv").is_none() {
                        *cube = json!({"size":[1,1,1],"uv":{}});
                    }
                }
            }
        }
        let mut request = json!({"limit":512});
        request["model"] = model;
        match app.uv_tool(&request, false) {
            Ok(report) => {
                let count = report["out_of_bounds"].as_u64().unwrap_or(0) as usize;
                let mut paths = report["issues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["type"] == "bounds")
                    .filter_map(|item| item["face"].as_str());
                for _ in 0..count {
                    self.record(
                        "uv_out_of_bounds",
                        paths.next().unwrap_or("uv"),
                        "Face extends beyond the atlas",
                    );
                }
                json!({"faces":report["faces"],"out_of_bounds":report["out_of_bounds"],"degenerate":report["degenerate"],"stretched":report["stretched"]})
            }
            Err(error) => {
                self.record("invalid_uv", "uv", &error.to_string());
                Value::Null
            }
        }
    }
}

impl App {
    pub(crate) fn model_check(&self, args: &Value) -> Result<Value> {
        let limit = args["limit"].as_u64().unwrap_or(20);
        ensure!((1..=100).contains(&limit), "Use limit 1..100");
        let source = text(args, "source")?;
        let model = self.read_json(source)?;
        let texture = map_size(self, &args["texture"])?;
        let emission = map_size(self, &args["emission"])?;
        let mut report = ModelReport {
            limit: limit as usize,
            count: 0,
            issues: Vec::new(),
            cubes: 0,
            textured: false,
        };
        if let Some(glow) = emission {
            match texture {
                None => report.record(
                    "emission_without_texture",
                    "emission",
                    "Expected a base texture",
                ),
                Some(base) if base != glow => report.record(
                    "emission_size",
                    "emission",
                    "Texture and emission sizes differ",
                ),
                _ => {}
            }
        }
        let mut bone_count = 0;
        let mut animations = 0;
        let mut resolution = None;
        let mut uv = Value::Null;
        let geometries = model["minecraft:geometry"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if let [geometry] = geometries {
            let desc = &geometry["description"];
            report.vectors(desc, "description", &["visible_bounds_offset"]);
            resolution = report.resolution(desc, texture);
            if let Some(bones) = geometry["bones"].as_array().filter(|v| !v.is_empty()) {
                bone_count = bones.len();
                let names = report.index_bones(bones);
                report.parents(bones, &names);
                if let Some(path) = args["animations"].as_str() {
                    animations = report.clip_links(&self.read_json(path)?, &names);
                }
                if report.textured
                    && let Some(size) = resolution
                {
                    uv = report.check_uv(self, model, size);
                }
            } else {
                report.record("missing_bones", "bones", "Expected a nonempty bones array");
            }
        } else {
            report.record(
                "geometry_count",
                "minecraft:geometry",
                "Expected exactly one geometry",
            );
        }
        Ok(json!({
            "ok":report.count==0,"bones":bone_count,"cubes":report.cubes,"animations":animations,
            "resolution":resolution,"texture_size":texture,"emission_size":emission,"uv":uv,
            "issues":report.issues,"issue_count":report.count,"truncated":report.count>report.limit
        }))
    }
}

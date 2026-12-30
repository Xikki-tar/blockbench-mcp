use super::{Scene, named};
use crate::{
    storage::text,
    uv::{self, vector},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type ProjectOwners = BTreeMap<String, (usize, bool)>;

fn identifier(value: &Value) -> Result<&str> {
    let id = text(value, "uuid")?;
    ensure!(id.len() <= 256, "Invalid project UUID");
    Ok(id)
}
fn project_box(cube: &mut Value, float_size: bool) -> Result<()> {
    let low = vector::<3>(&cube["from"])?;
    let high = vector::<3>(&cube["to"])?;
    let size = std::array::from_fn(|i| {
        let length = high[i] - low[i];
        if float_size {
            length
        } else {
            (length + 1e-7).floor()
        }
    });
    let offset = cube
        .get("uv_offset")
        .map(vector)
        .transpose()?
        .unwrap_or([0., 0.]);
    let mut box_uv = json!({"size":size,"uv":offset});
    uv::box_faces(&mut box_uv, size, cube["mirror_uv"] == true)?;
    let fallback = cube.get("faces").is_none();
    for face in uv::read_cube(&box_uv, "", true)? {
        let side = uv::NAMES[face.side];
        if !fallback && cube["faces"].get(side).is_none() {
            continue;
        }
        if fallback {
            cube["faces"][side] = json!({"texture":0});
        }
        let entry = cube["faces"].get_mut(side).context("Expected box face")?;
        ensure!(entry.is_object(), "Expected box face");
        let [[x, y], _, [u, v], _] = face.uv;
        entry["uv"] = json!([x, y, u, v]);
    }
    cube["box_uv"] = json!(true);
    Ok(())
}

fn project_clip(clip: &Value, names: &BTreeMap<String, String>) -> Result<Value> {
    let name = named(clip)?;
    ensure!(
        clip["anim_time_update"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty()),
        "Unsupported timeline expression"
    );
    let mut bones = json!({});
    let mut total = 0;
    for (uuid, animator) in clip["animators"]
        .as_object()
        .context("Expected animators")?
    {
        let Some(frames) = animator.get("keyframes") else {
            continue;
        };
        let items = frames.as_array().context("Expected project keyframes")?;
        if items.is_empty() {
            continue;
        }
        ensure!(
            animator["type"] == "bone"
                && animator["rotation_global"] != true
                && animator["quaternion_interpolation"] != true,
            "Only local Euler bone animation is supported"
        );
        let target = names.get(uuid).context("Unknown animator group UUID")?;
        for key in items {
            total += 1;
            ensure!(total <= 300_000, "Too many keys");
            let time = key["time"].as_f64().context("Missing key time")?;
            let channel = text(key, "channel")?;
            ensure!(
                matches!(channel, "position" | "rotation" | "scale"),
                "Unsupported key channel"
            );
            let mode = key
                .get("interpolation")
                .map(|v| v.as_str().context("Invalid interpolation"))
                .transpose()?
                .unwrap_or("linear");
            ensure!(
                matches!(mode, "linear" | "step")
                    && key.get("easing").is_none_or(|v| v == "linear" || v == ""),
                "Unsupported project interpolation"
            );
            let [point] = key["data_points"]
                .as_array()
                .context("Expected key data")?
                .as_slice()
            else {
                bail!("Expected one vector per key")
            };
            let mut xyz = [0.; 3];
            for (i, d) in ["x", "y", "z"].iter().enumerate() {
                let value = &point[*d];
                xyz[i] = value
                    .as_f64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .filter(|n| n.is_finite())
                    .context("Expected numeric key data")?;
            }
            let slot = &mut bones[target][channel][time.to_string()];
            ensure!(slot.is_null(), "Duplicate project key");
            *slot = json!({"vector":xyz,"lerp_mode":mode});
        }
    }
    let mut converted = json!({"bones":bones});
    if let Some(length) = clip.get("length") {
        converted["animation_length"] = length.clone();
    }
    Ok(json!({"animations":{(name):converted}}))
}
impl Scene {
    fn project_tree(
        &mut self,
        doc: &Value,
        animation: Option<&str>,
        use_uuid: bool,
    ) -> Result<ProjectOwners> {
        let mut groups = BTreeMap::new();
        if let Some(items) = doc.get("groups") {
            for g in items.as_array().context("Expected project groups")? {
                ensure!(
                    groups.len() < 8192 && groups.insert(identifier(g)?, g).is_none(),
                    "Duplicate or excessive project groups"
                );
            }
        }
        let mut names = BTreeMap::new();
        let mut owners = BTreeMap::new();
        let mut pending = vec![(
            doc["outliner"]
                .as_array()
                .context("Expected project outliner")?,
            None,
            true,
        )];
        let mut root = None;
        while let Some((nodes, parent, visible)) = pending.pop() {
            for node in nodes {
                if let Some(uuid) = node.as_str() {
                    let owner = if let Some(index) = parent {
                        index
                    } else {
                        match root {
                            None => {
                                let index = self.push_bone("$root", [0.; 3], [0.; 3])?;
                                root = Some(index);
                                index
                            }
                            Some(index) => index,
                        }
                    };
                    ensure!(
                        owners.len() < 8192
                            && owners.insert(uuid.to_owned(), (owner, visible)).is_none(),
                        "Duplicate or excessive outliner cubes"
                    );
                } else {
                    let uuid = identifier(node)?;
                    let group = groups.get(uuid).copied().unwrap_or(node);
                    let name = if use_uuid {
                        ensure!(group["name"].is_string(), "Unknown mesh group {uuid}");
                        uuid
                    } else {
                        named(group)?
                    };
                    let pivot = group
                        .get("origin")
                        .map(vector)
                        .transpose()?
                        .unwrap_or([0.; 3]);
                    let angle = group
                        .get("rotation")
                        .map(vector)
                        .transpose()?
                        .unwrap_or([0.; 3]);
                    let id = self.push_bone(name, pivot, angle)?;
                    self.bones[id].parent = parent;
                    ensure!(
                        names.insert(uuid.to_owned(), name.to_owned()).is_none(),
                        "Duplicate group UUID"
                    );
                    pending.push((
                        node["children"]
                            .as_array()
                            .context("Expected project children")?,
                        Some(id),
                        visible && group["visibility"] != false,
                    ));
                }
            }
        }
        if let Some(name) = animation {
            let clips = doc["animations"]
                .as_array()
                .context("No embedded animations")?;
            let mut matches = clips.iter().filter(|clip| clip["name"] == name);
            let clip = matches.next().context("Unknown embedded animation")?;
            ensure!(matches.next().is_none(), "Ambiguous animation name");
            self.set_animation(&project_clip(clip, &names)?, Some(name))?;
        }
        Ok(owners)
    }

    pub(crate) fn project_rig(doc: &Value, animation: &str) -> Result<(Self, ProjectOwners)> {
        let mut scene = Self::new("bbmodel", false);
        let owners = scene.project_tree(doc, Some(animation), true)?;
        scene.order()?;
        scene.duration = Some(scene.duration.unwrap_or_default());
        Ok((scene, owners))
    }

    pub(super) fn project(&mut self, doc: &mut Value, animation: Option<&str>) -> Result<()> {
        if let (Some(w), Some(h)) = (
            doc["resolution"]["width"].as_f64(),
            doc["resolution"]["height"].as_f64(),
        ) {
            self.sheet = Some([w, h]);
        }
        if let Some(textures) = doc.get("textures") {
            let list = textures.as_array().context("Expected project textures")?;
            if let [map] = list.as_slice() {
                self.embedded = map["source"]
                    .as_str()
                    .filter(|s| s.starts_with("data:image/png;base64,"))
                    .map(str::to_owned);
                if let (Some(w), Some(h)) = (map["uv_width"].as_f64(), map["uv_height"].as_f64()) {
                    self.sheet = Some([w, h]);
                }
            }
        }
        let mut owners = self.project_tree(doc, animation, false)?;
        let mut indices = vec![0; self.bones.len()];
        let mut lookup = vec![String::new(); self.bones.len()];
        for (bone, id) in &self.ids {
            lookup[*id] = bone.clone();
        }
        let mut ids = BTreeSet::new();
        let box_uv = doc["meta"]["box_uv"] == true;
        let float_size = doc["meta"]["model_format"] == "modded_entity";
        for (i, cube) in doc["elements"]
            .as_array_mut()
            .context("Expected elements")?
            .iter_mut()
            .enumerate()
        {
            ensure!(cube["type"] == "cube", "Only cube projects are supported");
            let uuid = identifier(cube)?.to_owned();
            ensure!(ids.insert(uuid.clone()), "Duplicate element UUID");
            let (owner, visible) = owners.remove(&uuid).context("Missing outliner cube")?;
            let index = indices[owner];
            indices[owner] += 1;
            if visible && cube["visibility"] != false {
                if cube["box_uv"].as_bool().unwrap_or(box_uv)
                    && (!self.clay || cube.get("faces").is_some())
                {
                    project_box(cube, float_size)?;
                }
                self.push_cube(cube, &lookup[owner], index, format!("/elements/{i}"), false)?;
            }
        }
        ensure!(owners.is_empty(), "Dangling outliner reference");
        Ok(())
    }
}

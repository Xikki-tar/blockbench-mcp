use crate::{
    App,
    animation::animation_sync::valid_label,
    storage::{json_bytes, model_format, text},
    texture,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

fn scale_number(value: &mut Value, factor: f64, precision: usize, strings: bool) -> Result<()> {
    let number = if strings && let Some(s) = value.as_str() {
        s.trim()
            .parse::<f64>()
            .context("Expected numeric position, not MoLang")?
    } else {
        value.as_f64().context("Expected numeric coordinate")?
    };
    let scaled = number * factor;
    ensure!(scaled.is_finite(), "Coordinate overflow");
    if factor == 1. {
        return Ok(());
    }
    let rounded = format!("{scaled:.precision$}").parse::<f64>()?;
    *value = if value.is_string() {
        let mut result = format!("{rounded:?}");
        if let Some((mantissa, exponent)) = result.split_once('e') {
            result = format!("{mantissa}e{:+03}", exponent.parse::<i32>()?);
        }
        Value::String(result)
    } else {
        json!(rounded)
    };
    Ok(())
}

fn scale_xyz(vector: &mut Value, factor: f64, position: bool) -> Result<()> {
    let values = vector
        .as_array_mut()
        .filter(|v| v.len() == 3)
        .context("Expected XYZ coordinates")?;
    for axis in values {
        scale_number(axis, factor, if position { 8 } else { 7 }, position)?;
    }
    Ok(())
}

fn scale_groups(nodes: &mut Value, factor: f64) -> Result<usize> {
    let mut count = 0;
    for node in nodes.as_array_mut().context("Expected a group list")? {
        if node.is_string() {
            continue;
        }
        ensure!(node.is_object(), "Expected an outliner group or UUID");
        if let Some(origin) = node.get_mut("origin") {
            scale_xyz(origin, factor, false)?;
            count += 1;
        }
        if let Some(children) = node.get_mut("children") {
            count += scale_groups(children, factor)?;
        }
    }
    Ok(count)
}

fn scale_geometry(project: &mut Value, factor: f64) -> Result<(usize, usize)> {
    let box_uv = project["meta"]["box_uv"] == true;
    let cubes = project["elements"]
        .as_array_mut()
        .context("Expected BBModel elements")?;
    for (index, cube) in cubes.iter_mut().enumerate() {
        ensure!(
            cube.is_object()
                && cube.get("type").is_none_or(|t| t == "cube")
                && cube.get("vertices").is_none(),
            "Expected cube geometry at element {index}"
        );
        ensure!(
            factor == 1.
                || !cube
                    .get("box_uv")
                    .and_then(Value::as_bool)
                    .unwrap_or(box_uv),
            "Convert automatic box UVs to per-face UVs before scaling"
        );
        for key in ["from", "to"] {
            scale_xyz(&mut cube[key], factor, false)
                .with_context(|| format!("Element {index}.{key}"))?;
        }
        if let Some(origin) = cube.get_mut("origin") {
            scale_xyz(origin, factor, false)?;
        }
        if let Some(inflate) = cube.get_mut("inflate") {
            scale_number(inflate, factor, 7, false)?;
        }
    }
    let count = cubes.len();
    let mut groups = 0;
    if let Some(items) = project.get_mut("groups") {
        groups = items.as_array().context("Expected BBModel groups")?.len();
        scale_groups(items, factor)?;
    }
    if let Some(tree) = project.get_mut("outliner") {
        let inline = scale_groups(tree, factor)?;
        if groups == 0 {
            groups = inline;
        }
    }
    Ok((count, groups))
}

fn scale_animations(project: &mut Value, factor: f64) -> Result<(usize, usize)> {
    let Some(animations) = project.get_mut("animations") else {
        return Ok((0, 0));
    };
    let clips = animations
        .as_array_mut()
        .context("Expected a BBModel animation list")?;
    let mut positions = 0;
    for clip in clips.iter_mut() {
        let tracks = clip
            .get_mut("animators")
            .and_then(Value::as_object_mut)
            .context("Expected BBModel animators")?;
        for track in tracks.values_mut() {
            ensure!(track.is_object(), "Invalid animator");
            let Some(keys) = track.get_mut("keyframes") else {
                continue;
            };
            for frame in keys.as_array_mut().context("Expected keyframe list")? {
                if text(frame, "channel")? != "position" {
                    continue;
                }
                let points = frame
                    .get_mut("data_points")
                    .and_then(Value::as_array_mut)
                    .filter(|v| !v.is_empty())
                    .context("Empty position key")?;
                for point in points {
                    for axis in ["x", "y", "z"] {
                        let coord = point
                            .get_mut(axis)
                            .context("Position key requires x, y and z")?;
                        scale_number(coord, factor, 8, true)?;
                    }
                }
                for key in ["bezier_left_value", "bezier_right_value"] {
                    if let Some(handle) = frame.get_mut(key) {
                        scale_xyz(handle, factor, true)?;
                    }
                }
                positions += 1;
            }
        }
    }
    Ok((clips.len(), positions))
}

fn replace_atlas(project: &mut Value, bytes: &[u8]) -> Result<()> {
    let textures = project["textures"]
        .as_array_mut()
        .filter(|v| v.len() == 1)
        .context("Expected one embedded PNG")?;
    let atlas = &mut textures[0];
    let source = text(atlas, "source")?;
    ensure!(
        source.starts_with("data:image/png;base64,")
            && atlas["internal"] != false
            && atlas["layers_enabled"] != true
            && atlas
                .get("layers")
                .is_none_or(|layers| layers.as_array().is_some_and(Vec::is_empty)),
        "Expected a single, embedded, unlayered PNG"
    );
    let (width, height) = texture::from_b64(source)?.dimensions();
    ensure!(
        texture::decode(bytes)?.dimensions() == (width, height),
        "Replacement PNG dimensions must match the embedded texture"
    );
    for (key, size) in [("width", width), ("height", height)] {
        ensure!(
            atlas
                .get(key)
                .is_none_or(|v| v.as_f64() == Some(f64::from(size))),
            "Inconsistent PNG {key}"
        );
    }
    atlas["source"] = Value::String(format!("data:image/png;base64,{}", STANDARD.encode(bytes)));
    Ok(())
}

impl App {
    pub(crate) fn project_copy(&self, args: &Value) -> Result<Value> {
        let source = text(args, "source")?;
        let out = text(args, "out")?;
        self.path(source, &["bbmodel"], false)?;
        self.path(out, &["bbmodel"], false)?;
        let mut project = self.read_json(source)?;
        ensure!(
            model_format(&project)? == "bbmodel",
            "Expected a Blockbench project"
        );
        let factor = args["scale"].as_f64().unwrap_or(1.);
        ensure!((0.001..=128.).contains(&factor), "Scale must be 0.001..128");
        if args.get("name").is_some() {
            let name = text(args, "name")?;
            valid_label(name).context("Invalid project name")?;
            project["name"] = json!(name);
        }
        if let Some(bounds) = args.get("visible_box") {
            let [w, h, _]: [f64; 3] = serde_json::from_value(bounds.clone())
                .context("Expected visible_box [width,height,y_offset]")?;
            ensure!(w >= 0. && h >= 0., "Negative visible box size");
            project["visible_box"] = bounds.clone();
        }
        let (cubes, groups) = scale_geometry(&mut project, factor)?;
        let (animations, position_keys) = scale_animations(&mut project, factor)?;
        let texture_replaced = args.get("texture").is_some();
        if texture_replaced {
            replace_atlas(&mut project, &self.read(text(args, "texture")?, &["png"])?)?;
        }
        self.write(out, &["bbmodel"], &json_bytes(&project)?)?;
        Ok(
            json!({"format":"bbmodel","file":out,"name":project["name"],"scale":factor,
             "cubes":cubes,"groups":groups,"animations":animations,"position_keys":position_keys,
             "texture_replaced":texture_replaced}),
        )
    }
}

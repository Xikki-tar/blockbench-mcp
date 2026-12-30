use crate::{
    App,
    storage::{model_format, text},
    texture, uv,
};
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

const ADDED: &str = "added";
const REMOVED: &str = "removed";
const CHANGED: &str = "changed";
const CATEGORIES: [&str; 7] = [
    "bones",
    "geometry",
    "surfaces",
    "uv",
    "metadata",
    "animations",
    "texture",
];

#[derive(Default, Serialize)]
struct Counts {
    added: usize,
    removed: usize,
    changed: usize,
}

#[derive(Default, Serialize)]
struct Totals {
    bones: usize,
    cubes: usize,
    faces: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    animations: Option<usize>,
}

struct Report {
    epsilon: f64,
    limit: usize,
    counts: BTreeMap<&'static str, Counts>,
    count: usize,
    changes: Vec<Value>,
}

struct Part {
    index: usize,
    name: String,
    data: Value,
    cubes: Vec<Part>,
}

struct Project {
    groups: Vec<Part>,
    root: Vec<Part>,
    totals: Totals,
    metadata: Value,
    atlas: Value,
    pixels: RgbaImage,
    clips: Value,
}

struct Outline {
    groups: Vec<Value>,
    owners: BTreeMap<String, Option<usize>>,
    names: BTreeMap<String, String>,
}

fn take_list(data: &mut Value, field: &str) -> Result<Vec<Value>> {
    match data
        .as_object_mut()
        .context("Expected BBModel object")?
        .remove(field)
    {
        Some(Value::Array(items)) => Ok(items),
        None => Ok(Vec::new()),
        _ => anyhow::bail!("Expected a list in BBModel {field}"),
    }
}

fn clean(data: &mut Value, extra: &[&str]) -> Result<()> {
    let obj = data.as_object_mut().context("Expected BBModel object")?;
    for field in [
        "uuid",
        "selected",
        "primary_selected",
        "isOpen",
        "locked",
        "_static",
        "saved",
        "path",
        "relative_path",
        "scope",
    ]
    .iter()
    .chain(extra)
    {
        obj.remove(*field);
    }
    Ok(())
}

fn project_atlas(doc: &mut Value) -> Result<(Value, RgbaImage)> {
    let mut maps = take_list(doc, "textures")?;
    ensure!(maps.len() == 1, "Expected exactly one embedded BBModel PNG");
    let mut atlas = maps.pop().unwrap();
    let source = text(&atlas, "source")?;
    ensure!(
        source.starts_with("data:image/png;base64,")
            && atlas["internal"] != false
            && atlas["layers_enabled"] != true
            && empty_list(&atlas, "layers"),
        "Expected an embedded, unlayered BBModel PNG"
    );
    let pixels = texture::from_b64(source)?;
    for (field, size) in [("width", pixels.width()), ("height", pixels.height())] {
        ensure!(
            atlas
                .get(field)
                .is_none_or(|v| v.as_f64() == Some(f64::from(size))),
            "Inconsistent BBModel texture {field}"
        );
    }
    atlas.as_object_mut().unwrap().remove("source");
    Ok((atlas, pixels))
}

fn empty_list(data: &Value, field: &str) -> bool {
    data.get(field)
        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
}

fn outline(doc: &mut Value) -> Result<Outline> {
    let mut groups = take_list(doc, "groups")?;
    ensure!(groups.len() <= 65536, "Too many BBModel groups");
    let split = !groups.is_empty();
    let mut slots = BTreeMap::new();
    for (index, group) in groups.iter().enumerate() {
        let id = text(group, "uuid")?;
        ensure!(
            id.len() <= 256 && slots.insert(id.to_owned(), index).is_none(),
            "Duplicate or invalid group UUID"
        );
    }
    let mut names = BTreeMap::new();
    let mut unique = BTreeSet::new();
    let mut owners = BTreeMap::new();
    let mut stack: Vec<(Option<usize>, Value)> = take_list(doc, "outliner")?
        .into_iter()
        .rev()
        .map(|node| (None, node))
        .collect();
    while let Some((parent, mut node)) = stack.pop() {
        if let Value::String(id) = node {
            ensure!(
                !id.is_empty()
                    && id.len() <= 256
                    && owners.len() < 65536
                    && owners.insert(id, parent).is_none(),
                "Duplicate or invalid outliner element"
            );
            continue;
        }
        let id = text(&node, "uuid")?.to_owned();
        ensure!(
            id.len() <= 256 && node["children"].is_array(),
            "Invalid outliner group"
        );
        let children = take_list(&mut node, "children")?;
        let index = if split {
            let slot = slots
                .remove(&id)
                .context("Unknown or repeated outliner group")?;
            clean(&mut node, &["type", "color", "autouv"])?;
            ensure!(
                node.as_object()
                    .unwrap()
                    .iter()
                    .all(|(field, value)| groups[slot].get(field) == Some(value)),
                "Conflicting BBModel group and outliner fields"
            );
            slot
        } else {
            ensure!(groups.len() < 65536, "Too many BBModel groups");
            groups.push(node);
            groups.len() - 1
        };
        let parent_name = parent.map(|i| groups[i]["name"].clone());
        let group = &mut groups[index];
        let name = text(group, "name")?.to_owned();
        ensure!(
            name.len() <= 1024 && unique.insert(name.clone()) && names.insert(id, name).is_none(),
            "Ambiguous BBModel group name or UUID"
        );
        ensure!(
            empty_list(group, "children")
                && group.get("cubes").is_none()
                && group.get("type").is_none_or(|t| t == "group"),
            "Unsupported nested BBModel group data"
        );
        clean(group, &["type", "children", "color", "autouv", "parent"])?;
        if let Some(name) = parent_name {
            group["parent"] = name;
        }
        for field in ["origin", "rotation"] {
            if let Some(v) = group.get(field) {
                uv::vector::<3>(v)?;
            }
        }
        stack.extend(children.into_iter().rev().map(|child| (Some(index), child)));
    }
    ensure!(slots.is_empty(), "Unreferenced BBModel group");
    Ok(Outline {
        groups,
        owners,
        names,
    })
}

fn project_cube(cube: &mut Value, atlas: &Value, default_box: bool) -> Result<()> {
    ensure!(
        cube.get("type").is_none_or(|t| t == "cube") && cube.get("vertices").is_none(),
        "Only BBModel cubes are supported"
    );
    clean(cube, &["type", "color", "autouv", "allow_mirror_modeling"])?;
    for field in ["origin", "rotation"] {
        if let Some(v) = cube.get(field) {
            uv::vector::<3>(v)?;
        }
    }
    ensure!(
        cube.get("box_uv").is_none_or(Value::is_boolean),
        "Expected a boolean BBModel box_uv flag"
    );
    let box_uv = cube["box_uv"].as_bool().unwrap_or(default_box);
    cube["box_uv"] = json!(box_uv);
    if let Some(offset) = cube.get("uv_offset") {
        uv::vector::<2>(offset)?;
    }
    if box_uv && cube.get("faces").is_none() {
        for side in uv::NAMES {
            cube["faces"][side] = json!({"texture":0});
        }
    }
    let faces = cube["faces"]
        .as_object_mut()
        .context("Expected BBModel cube faces")?;
    faces.retain(|_, face| !face.get("texture").is_some_and(Value::is_null));
    for (side, face) in faces {
        ensure!(
            uv::NAMES.contains(&side.as_str())
                && face.is_object()
                && (box_uv || face.get("uv").is_some()),
            "Invalid BBModel face or missing UV"
        );
        if let Some(reference) = face.get_mut("texture") {
            ensure!(
                *reference == 0
                    || *reference == "0"
                    || *reference == "#0"
                    || reference
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && (atlas["uuid"] == s || atlas["id"] == s)),
                "Unresolved BBModel face texture"
            );
            *reference = json!(0);
        }
    }
    uv::read_cube(cube, "BBModel", false)?;
    Ok(())
}

fn project(mut doc: Value) -> Result<Project> {
    let (mut atlas, pixels) = project_atlas(&mut doc)?;
    let explicit = doc.get("outliner").is_some();
    let Outline {
        groups,
        mut owners,
        names,
    } = outline(&mut doc)?;
    ensure!(doc["elements"].is_array(), "Missing BBModel elements");
    let mut items = take_list(&mut doc, "elements")?;
    ensure!(
        groups.len() + items.len() <= 65536,
        "Too many BBModel parts"
    );
    let mut targets = Vec::with_capacity(items.len());
    let mut ids = BTreeSet::new();
    ensure!(
        doc["meta"].get("box_uv").is_none_or(Value::is_boolean),
        "Expected a boolean project box_uv flag"
    );
    let default_box = doc["meta"]["box_uv"] == true;
    for cube in &mut items {
        let parent = if explicit {
            let id = text(cube, "uuid")?;
            ensure!(!names.contains_key(id), "Group and cube UUID collide");
            owners
                .remove(id)
                .context("Missing or repeated BBModel cube reference")?
        } else {
            if let Some(id) = cube.get("uuid") {
                ensure!(
                    ids.insert(id.as_str().context("Invalid cube UUID")?.to_owned()),
                    "Duplicate cube UUID"
                );
            }
            None
        };
        targets.push(parent);
        project_cube(cube, &atlas, default_box)?;
    }
    ensure!(owners.is_empty(), "Dangling BBModel cube reference");
    let mut totals = Totals::default();
    let mut bins: Vec<Vec<Part>> = (0..groups.len()).map(|_| Vec::new()).collect();
    let mut root = Vec::new();
    for part in parts(Value::Array(items), false, true, &mut totals)? {
        if let Some(index) = targets[part.index] {
            bins[index].push(part);
        } else {
            root.push(part);
        }
    }
    let mut groups = parts(Value::Array(groups), true, false, &mut totals)?;
    for part in &mut groups {
        part.cubes = std::mem::take(&mut bins[part.index]);
    }
    let clips = project_clips(take_list(&mut doc, "animations")?, &names)?;
    ensure!(
        empty_list(&doc, "animation_controllers"),
        "BBModel animation controllers are unsupported"
    );
    clean(
        &mut atlas,
        &[
            "id",
            "internal",
            "layers",
            "layers_enabled",
            "width",
            "height",
            "sync_to_project",
        ],
    )?;
    clean(
        &mut doc,
        &[
            "geckolib_filepath_cache",
            "timeline_setups",
            "animation_controllers",
            "variable_placeholder_buttons",
        ],
    )?;
    Ok(Project {
        groups,
        root,
        totals,
        metadata: doc,
        atlas,
        pixels,
        clips,
    })
}

fn project_key(mut frame: Value) -> Result<(String, String, Value)> {
    let channel = text(&frame, "channel")?;
    ensure!(
        matches!(channel, "position" | "rotation" | "scale"),
        "Unsupported BBModel animation channel"
    );
    let channel = channel.to_owned();
    let time = frame["time"]
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.)
        .context("Invalid BBModel key time")?;
    let time = if time == 0. {
        "0".to_owned()
    } else {
        time.to_string()
    };
    clean(&mut frame, &["time", "channel", "color"])?;
    if frame.get("interpolation").is_none() {
        frame["interpolation"] = json!("linear");
    }
    let mut points = take_list(&mut frame, "data_points")?;
    ensure!(
        (1..=2).contains(&points.len()) && frame.get("vector").is_none(),
        "Expected one or two BBModel key points"
    );
    for point in &mut points {
        for field in ["x", "y", "z"] {
            let axis = point
                .get_mut(field)
                .context("Expected BBModel XYZ key data")?;
            if let Some(s) = axis.as_str() {
                if let Ok(number) = s.trim().parse::<f64>() {
                    ensure!(number.is_finite(), "Invalid BBModel key number");
                    *axis = json!(number);
                }
            } else {
                ensure!(axis.is_number(), "Expected a numeric key or MoLang string");
            }
        }
    }
    if points.len() == 1 && points[0].as_object().is_some_and(|obj| obj.len() == 3) {
        frame["vector"] = Value::Array(["x", "y", "z"].map(|axis| points[0][axis].take()).into());
    } else {
        frame["data_points"] = Value::Array(points);
    }
    Ok((channel, time, frame))
}

fn project_clips(clips: Vec<Value>, names: &BTreeMap<String, String>) -> Result<Value> {
    let mut output = json!({"animations":{}});
    let mut total = 0usize;
    for mut clip in clips {
        let label = text(&clip, "name")?.to_owned();
        ensure!(
            label.len() <= 1024 && output["animations"].get(&label).is_none(),
            "Ambiguous BBModel clip name"
        );
        let Some(Value::Object(animators)) = clip.as_object_mut().unwrap().remove("animators")
        else {
            anyhow::bail!("Expected BBModel animators")
        };
        ensure!(clip.get("bones").is_none(), "Unexpected embedded bones map");
        clean(&mut clip, &["name", "snapping"])?;
        clip["bones"] = json!({});
        for (id, mut track) in animators {
            let name = names.get(&id).context("Unknown BBModel animator group")?;
            ensure!(
                track.get("type").is_none_or(|t| t == "bone"),
                "Only BBModel bone animators are supported"
            );
            let frames = take_list(&mut track, "keyframes")?;
            total += frames.len();
            ensure!(total <= 300000, "Too many BBModel keys");
            clean(&mut track, &["name", "type"])?;
            let mut channels = json!({});
            for frame in frames {
                let (channel, time, key) = project_key(frame)?;
                let slot = &mut channels[channel][time];
                ensure!(slot.is_null(), "Duplicate BBModel animation key");
                *slot = key;
            }
            if track.as_object().is_some_and(|map| !map.is_empty()) {
                channels["settings"] = track;
            }
            clip["bones"][name] = channels;
        }
        output["animations"][label] = clip;
    }
    Ok(output)
}

fn short(name: &str) -> String {
    name.chars().take(128).collect()
}

fn brief(value: &Value) -> Value {
    match value {
        Value::String(s) => json!(short(s)),
        Value::Array(values)
            if values.len() <= 4 && values.iter().all(|v| v.is_number() || v.is_string()) =>
        {
            Value::Array(values.iter().map(brief).collect())
        }
        Value::Array(values) => json!({"items":values.len()}),
        Value::Object(obj) => json!({"fields":obj.len()}),
        _ => value.clone(),
    }
}

fn compare_json(left: &Value, right: &Value, epsilon: f64) -> Ordering {
    use Value::*;
    let rank = |v: &Value| match v {
        Null => 0,
        Bool(_) => 1,
        Number(_) => 2,
        String(_) => 3,
        Array(_) => 4,
        Object(_) => 5,
    };
    match (left, right) {
        (Bool(a), Bool(b)) => a.cmp(b),
        (Number(a), Number(b)) => {
            let integer = |n: &serde_json::Number| {
                n.as_i64()
                    .map(i128::from)
                    .or_else(|| n.as_u64().map(i128::from))
                    .or_else(|| {
                        let value = n.as_f64()?;
                        (value.fract() == 0. && value.abs() < 1e22).then_some(value as i128)
                    })
            };
            if let (Some(x), Some(y)) = (integer(a), integer(b)) {
                if x.abs_diff(y) <= epsilon as u128 {
                    return Ordering::Equal;
                }
                return x.cmp(&y);
            }
            let (x, y) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            if (x - y).abs() <= epsilon {
                Ordering::Equal
            } else {
                x.total_cmp(&y)
            }
        }
        (String(a), String(b)) => a.cmp(b),
        (Array(a), Array(b)) => a
            .iter()
            .zip(b)
            .map(|(x, y)| compare_json(x, y, epsilon))
            .find(|ord| !ord.is_eq())
            .unwrap_or_else(|| a.len().cmp(&b.len())),
        (Object(a), Object(b)) => a
            .iter()
            .zip(b)
            .map(|((k, x), (l, y))| k.cmp(l).then_with(|| compare_json(x, y, epsilon)))
            .find(|ord| !ord.is_eq())
            .unwrap_or_else(|| a.len().cmp(&b.len())),
        _ => rank(left).cmp(&rank(right)),
    }
}

fn compare_parts(a: &Part, b: &Part, stage: usize, epsilon: f64) -> Ordering {
    let names = a.name.cmp(&b.name);
    if !names.is_eq() || stage == 3 {
        return names;
    }
    for key in [
        "origin", "from", "pivot", "size", "to", "rotation", "inflate", "parent",
    ] {
        let cmp = compare_json(&a.data[key], &b.data[key], epsilon);
        if !cmp.is_eq() {
            return cmp;
        }
    }
    if stage == 2 {
        return Ordering::Equal;
    }
    compare_json(&a.data, &b.data, epsilon).then_with(|| {
        a.cubes
            .iter()
            .zip(&b.cubes)
            .map(|(x, y)| compare_parts(x, y, stage, epsilon))
            .find(|ord| !ord.is_eq())
            .unwrap_or_else(|| a.cubes.len().cmp(&b.cubes.len()))
    })
}

fn parts(mut nodes: Value, bones: bool, java: bool, totals: &mut Totals) -> Result<Vec<Part>> {
    let list = nodes
        .as_array_mut()
        .context("Expected an array of bones or cubes")?;
    ensure!(
        list.len() <= 65536 && totals.cubes + totals.bones + list.len() <= 65536,
        "At most 65536 bones and cubes per model"
    );
    if bones {
        totals.bones += list.len();
    } else {
        totals.cubes += list.len();
    }
    let mut result = Vec::with_capacity(list.len());
    for (index, mut data) in list.drain(..).enumerate() {
        let obj = data
            .as_object_mut()
            .context("Expected a bone or cube object")?;
        let name = match obj.remove("name") {
            Some(Value::String(name)) => name,
            None => String::new(),
            _ => anyhow::bail!("Expected a string name"),
        };
        let mut cubes = Vec::new();
        if bones {
            if let Some(children) = obj.remove("cubes") {
                cubes = parts(children, false, false, totals)?;
            }
        } else if let Some(map) = obj.get(if java { "faces" } else { "uv" }) {
            if !java && map.is_array() {
                ensure!(
                    map.as_array()
                        .is_some_and(|v| v.len() == 2 && v.iter().all(Value::is_number)),
                    "Expected a box UV pair"
                );
                totals.faces += 6;
            } else {
                let faces = map.as_object().context("Expected a face map")?;
                ensure!(
                    faces.values().all(Value::is_object),
                    "Expected face objects"
                );
                totals.faces += faces.len();
            }
        }
        result.push(Part {
            index,
            name,
            data,
            cubes,
        });
    }
    result.sort_by(|a, b| compare_parts(a, b, 0, 0.));
    Ok(result)
}

fn grid_order(a: &Part, b: &Part, epsilon: f64) -> Ordering {
    let coordinate = |part: &Part, key: &str, i: usize| {
        let v = part.data[key]
            .get(i)
            .and_then(Value::as_f64)
            .unwrap_or_default();
        (v / (epsilon * 2.)).round() as i64
    };
    let mut order = a.name.cmp(&b.name);
    for field in ["origin", "from", "pivot", "size", "to", "rotation"] {
        for i in 0..3 {
            if !order.is_eq() {
                return order;
            }
            order = coordinate(a, field, i).cmp(&coordinate(b, field, i));
        }
    }
    order
}

fn pairs<'a>(
    left: &'a [Part],
    right: &'a [Part],
    epsilon: f64,
) -> Vec<(Option<&'a Part>, Option<&'a Part>)> {
    let mut pairs = Vec::new();
    let mut old: Vec<_> = left.iter().collect();
    let mut new: Vec<_> = right.iter().collect();
    for stage in 0..=3 {
        if stage == 1 && epsilon == 0. {
            continue;
        }
        if stage == 1 {
            old.sort_by(|x, y| grid_order(x, y, epsilon));
            new.sort_by(|x, y| grid_order(x, y, epsilon));
        } else if stage == 2 && epsilon > 0. {
            old.sort_by(|x, y| compare_parts(x, y, 0, 0.));
            new.sort_by(|x, y| compare_parts(x, y, 0, 0.));
        }
        let (mut a, mut b) = (old.into_iter().peekable(), new.into_iter().peekable());
        old = Vec::new();
        new = Vec::new();
        let tolerance = if stage == 1 { epsilon } else { 0. };
        while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
            match compare_parts(x, y, stage, tolerance) {
                Ordering::Equal => pairs.push((a.next(), b.next())),
                Ordering::Less => old.push(a.next().unwrap()),
                Ordering::Greater => new.push(b.next().unwrap()),
            }
        }
        old.extend(a);
        new.extend(b);
        if old.is_empty() || new.is_empty() {
            break;
        }
    }
    pairs.extend(old.into_iter().map(|x| (Some(x), None)));
    pairs.extend(new.into_iter().map(|y| (None, Some(y))));
    pairs
}

fn fields<'a>(a: &'a Value, b: &'a Value) -> impl Iterator<Item = &'a str> {
    let keys = |obj: &'a Value| obj.as_object().into_iter().flat_map(|m| m.keys());
    keys(a)
        .chain(keys(b).filter(|k| a.get(*k).is_none()))
        .map(String::as_str)
}

fn action(a: bool, b: bool) -> &'static str {
    if !a {
        ADDED
    } else if !b {
        REMOVED
    } else {
        CHANGED
    }
}

impl Report {
    fn record(&mut self, category: &'static str, kind: &str, detail: impl FnOnce() -> Value) {
        let tally = self.counts.entry(category).or_default();
        match kind {
            ADDED => tally.added += 1,
            REMOVED => tally.removed += 1,
            _ => tally.changed += 1,
        }
        self.count += 1;
        if self.changes.len() < self.limit {
            let mut item = detail();
            item["category"] = json!(category);
            item["kind"] = json!(kind);
            self.changes.push(item);
        }
    }

    fn properties(
        &mut self,
        a: &Value,
        b: &Value,
        classify: impl Fn(&str) -> &'static str,
        at: impl Fn() -> Value,
    ) {
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for field in fields(a, b) {
            let category = classify(field);
            if category.is_empty()
                || (a.get(field).is_some()
                    && b.get(field).is_some()
                    && compare_json(&a[field], &b[field], self.epsilon).is_eq())
            {
                continue;
            }
            groups.entry(category).or_default().push(field);
        }
        for (category, keys) in groups {
            self.record(category, CHANGED, || {
                let mut item = at();
                item["fields"] = Value::Array(
                    keys.iter()
                        .take(8)
                        .map(|key| {
                            let mut delta = json!({"field":short(key)});
                            if let Some(value) = a.get(*key) {
                                delta["before"] = brief(value);
                            }
                            if let Some(value) = b.get(*key) {
                                delta["after"] = brief(value);
                            }
                            delta
                        })
                        .collect(),
                );
                item["field_count"] = json!(keys.len());
                item
            });
        }
    }

    fn compare_cubes(&mut self, a: &[Part], b: &[Part], java: bool, parent: impl Fn() -> Value) {
        for (old, new) in pairs(a, b, self.epsilon) {
            let cube = || {
                let mut v = parent();
                v["cube"] = json!(short(&old.or(new).unwrap().name));
                v["source_cube"] = json!(old.map(|part| part.index));
                v["target_cube"] = json!(new.map(|part| part.index));
                v
            };
            let (Some(x), Some(y)) = (old, new) else {
                self.record("geometry", action(old.is_some(), new.is_some()), cube);
                continue;
            };
            let (x, y) = (&x.data, &y.data);
            let faces = if java { "faces" } else { "uv" };
            let box_uv = !java && (x[faces].is_array() || y[faces].is_array());
            self.properties(
                x,
                y,
                |key| match key {
                    k if k == faces && !box_uv => "",
                    "uv" | "mirror" | "mirror_uv" | "box_uv" | "uv_offset" => "uv",
                    "shade" | "visibility" | "material_instance" | "color" | "render_order"
                    | "light_emission" => "surfaces",
                    _ => "geometry",
                },
                cube,
            );
            if box_uv {
                continue;
            }
            let (x, y) = (&x[faces], &y[faces]);
            for name in fields(x, y) {
                let face = || {
                    let mut v = cube();
                    v["face"] = json!(short(name));
                    v
                };
                match (x.get(name), y.get(name)) {
                    (Some(u), Some(v)) => self.properties(
                        u,
                        v,
                        |key| match key {
                            "uv" | "uv_size" | "uv_rotation" | "rotation" => "uv",
                            _ => "surfaces",
                        },
                        face,
                    ),
                    (u, v) => self.record("surfaces", action(u.is_some(), v.is_some()), face),
                }
            }
        }
    }

    fn compare_bones(&mut self, a: &[Part], b: &[Part], project: bool) {
        for (old, new) in pairs(a, b, self.epsilon) {
            let bone = || {
                json!({"bone":short(&old.or(new).unwrap().name),
                "source_bone":old.map(|v| v.index),"target_bone":new.map(|v| v.index)})
            };
            if let (Some(x), Some(y)) = (old, new) {
                self.properties(
                    &x.data,
                    &y.data,
                    |key| match key {
                        "mirror" | "mirror_uv" => "uv",
                        "material_instance" => "surfaces",
                        _ => "bones",
                    },
                    bone,
                );
            } else {
                self.record("bones", action(old.is_some(), new.is_some()), bone);
            }
            self.compare_cubes(
                old.map_or(&[], |v| v.cubes.as_slice()),
                new.map_or(&[], |v| v.cubes.as_slice()),
                project,
                bone,
            );
        }
    }

    fn projects(&mut self, a: Project, b: Project, mask: bool) -> Result<([Totals; 2], Value)> {
        self.compare_bones(&a.groups, &b.groups, true);
        self.compare_cubes(&a.root, &b.root, true, || json!({}));
        self.properties(
            &a.metadata,
            &b.metadata,
            |key| match key {
                "resolution" => "uv",
                _ => "metadata",
            },
            || json!({"path":"project"}),
        );
        self.properties(
            &a.atlas,
            &b.atlas,
            |key| match key {
                "uv_width" | "uv_height" => "uv",
                _ => "surfaces",
            },
            || json!({"path":"atlas"}),
        );
        let mut totals = [a.totals, b.totals];
        self.animations(a.clips, b.clips, &mut totals)?;
        let bitmap = self.texture(a.pixels, b.pixels, mask)?;
        Ok((totals, bitmap))
    }

    fn models(&mut self, mut a: Value, mut b: Value, java: bool) -> Result<[Totals; 2]> {
        let mut first = Totals::default();
        let mut second = Totals::default();
        if java {
            ensure!(
                [&a, &b]
                    .iter()
                    .all(|d| d.get("textures").is_none_or(Value::is_object)),
                "Expected a Java textures object"
            );
            let left = parts(a["elements"].take(), false, true, &mut first)?;
            let right = parts(b["elements"].take(), false, true, &mut second)?;
            self.compare_cubes(&left, &right, true, || json!({}));
            self.properties(
                &a["textures"],
                &b["textures"],
                |_| "surfaces",
                || json!({"path":"textures"}),
            );
        } else {
            let extract = |doc: &mut Value| -> Result<Value> {
                let mut items = doc["minecraft:geometry"].take();
                let list = items.as_array_mut().context("Expected geometry")?;
                ensure!(
                    list.len() == 1 && list[0].is_object(),
                    "Expected exactly one GeckoLib geometry"
                );
                ensure!(
                    list[0].get("description").is_none_or(Value::is_object),
                    "Expected a geometry description object"
                );
                Ok(list.pop().unwrap())
            };
            let (mut x, mut y) = (extract(&mut a)?, extract(&mut b)?);
            let left = parts(x["bones"].take(), true, false, &mut first)?;
            let right = parts(y["bones"].take(), true, false, &mut second)?;
            self.compare_bones(&left, &right, false);
            self.properties(
                &x["description"],
                &y["description"],
                |key| match key {
                    "texture_width" | "texture_height" => "uv",
                    _ => "metadata",
                },
                || json!({"path":"description"}),
            );
            self.properties(
                &x,
                &y,
                |key| if key == "description" { "" } else { "metadata" },
                || json!({"path":"geometry"}),
            );
        }
        self.properties(
            &a,
            &b,
            |key| match key {
                "textures" if java => "",
                "texture_size" => "uv",
                "ambientocclusion" | "render_type" => "surfaces",
                _ => "metadata",
            },
            || json!({"path":"model"}),
        );
        Ok([first, second])
    }

    fn channel(&mut self, a: &Value, b: &Value, at: impl Fn() -> Value) -> Result<()> {
        if let (Some(left), Some(right)) = (timed_keys(a)?, timed_keys(b)?) {
            let (mut i, mut j, mut differences) = (0, 0, 0);
            let mut first = None;
            while i < left.len() || j < right.len() {
                let (x, y) = (left.get(i), right.get(j));
                let order = match (x, y) {
                    (Some((t, u)), Some((s, v))) if (t - s).abs() <= self.epsilon => {
                        if compare_json(u, v, self.epsilon).is_eq() {
                            i += 1;
                            j += 1;
                            continue;
                        }
                        Ordering::Equal
                    }
                    (Some((t, _)), Some((s, _))) => t.total_cmp(s),
                    (Some(_), None) => Ordering::Less,
                    _ => Ordering::Greater,
                };
                if differences == 0 && self.changes.len() < self.limit {
                    let key = |(time, value): &(f64, &Value)| json!({"time":time,"value":brief(value.get("vector").unwrap_or(value))});
                    let mut delta = json!({});
                    if !order.is_gt() {
                        delta["before"] = key(x.unwrap());
                    }
                    if !order.is_lt() {
                        delta["after"] = key(y.unwrap());
                    }
                    if order.is_eq()
                        && let (Some((_, before)), Some((_, after))) = (x, y)
                        && before.is_object()
                        && after.is_object()
                    {
                        delta["fields"] = json!(
                            fields(before, after)
                                .filter(|field| before.get(*field).is_none()
                                    || after.get(*field).is_none()
                                    || !compare_json(&before[*field], &after[*field], self.epsilon)
                                        .is_eq())
                                .take(8)
                                .map(short)
                                .collect::<Vec<_>>()
                        );
                    }
                    first = Some(delta);
                }
                differences += 1;
                i += usize::from(!order.is_gt());
                j += usize::from(!order.is_lt());
            }
            if differences > 0 {
                self.record("animations", CHANGED, || {
                    let mut delta = at();
                    delta["different_keys"] = json!(differences);
                    delta["first_key"] = json!(first);
                    delta
                });
            }
        } else if !compare_json(a, b, self.epsilon).is_eq() {
            self.record("animations", CHANGED, || {
                let mut delta = at();
                delta["before"] = brief(a);
                delta["after"] = brief(b);
                delta
            });
        }
        Ok(())
    }

    fn animations(&mut self, a: Value, b: Value, totals: &mut [Totals; 2]) -> Result<()> {
        for (sum, doc) in totals.iter_mut().zip([&a, &b]) {
            ensure!(
                model_format(doc)? == "animations",
                "Expected a GeckoLib animation file"
            );
            let clips = doc["animations"]
                .as_object()
                .context("Expected animations")?;
            sum.animations = Some(clips.len());
            for clip in clips.values() {
                ensure!(clip.is_object(), "Expected an animation object");
                if let Some(bones) = clip.get("bones") {
                    let tracks = bones.as_object().context("Expected a bones object")?;
                    ensure!(
                        tracks.values().all(Value::is_object),
                        "Expected animation tracks"
                    );
                }
            }
        }
        self.properties(
            &a,
            &b,
            |key| {
                if key == "animations" {
                    ""
                } else {
                    "animations"
                }
            },
            || json!({"path":"animation_file"}),
        );
        let (a, b) = (&a["animations"], &b["animations"]);
        for name in fields(a, b) {
            let clip = || json!({"animation":short(name)});
            let (Some(x), Some(y)) = (a.get(name), b.get(name)) else {
                self.record(
                    "animations",
                    action(a.get(name).is_some(), b.get(name).is_some()),
                    clip,
                );
                continue;
            };
            self.properties(
                x,
                y,
                |key| if key == "bones" { "" } else { "animations" },
                clip,
            );
            let (x, y) = (&x["bones"], &y["bones"]);
            for bone in fields(x, y) {
                let track = || json!({"animation":short(name),"bone":short(bone)});
                let (Some(l), Some(r)) = (x.get(bone), y.get(bone)) else {
                    self.record(
                        "animations",
                        action(x.get(bone).is_some(), y.get(bone).is_some()),
                        track,
                    );
                    continue;
                };
                for channel in fields(l, r) {
                    let at = || json!({"animation":short(name),"bone":short(bone),"channel":short(channel)});
                    match (l.get(channel), r.get(channel)) {
                        (Some(u), Some(v)) => self.channel(u, v, at)?,
                        (u, v) => self.record("animations", action(u.is_some(), v.is_some()), at),
                    }
                }
            }
        }
        Ok(())
    }

    fn texture(&mut self, a: RgbaImage, b: RgbaImage, mask: bool) -> Result<Value> {
        let w = a.width().max(b.width());
        let h = a.height().max(b.height());
        let mut pixels = mask.then(|| RgbaImage::new(w, h));
        let mut bounds = [w, h, 0, 0];
        let mut count = 0u32;
        for y in 0..h {
            for x in 0..w {
                if a.get_pixel_checked(x, y) == b.get_pixel_checked(x, y) {
                    continue;
                }
                count += 1;
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + 1),
                    bounds[3].max(y + 1),
                ];
                if let Some(img) = pixels.as_mut() {
                    img.put_pixel(x, y, Rgba([255, 64, 160, 255]));
                }
            }
        }
        let summary = json!({"source_size":a.dimensions(),"target_size":b.dimensions(),
            "changed_pixels":count,"bounds":(count>0).then_some(bounds)});
        if count > 0 {
            self.record("texture", CHANGED, || summary.clone());
        }
        let mut result = json!({"texture":summary});
        if let Some(image) = pixels {
            result["png_base64"] = json!(texture::to_b64(&image)?);
        }
        Ok(result)
    }
}

fn timed_keys(channel: &Value) -> Result<Option<Vec<(f64, &Value)>>> {
    let Some(map) = channel.as_object() else {
        return Ok(None);
    };
    let mut keys = Vec::new();
    for (name, key) in map {
        let Ok(time) = name.parse::<f64>() else {
            return Ok(None);
        };
        ensure!(time.is_finite(), "Expected a finite key time");
        keys.push((time, key));
    }
    keys.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    ensure!(
        !keys.windows(2).any(|p| p[0].0 == p[1].0),
        "Duplicate numeric key time"
    );
    Ok(Some(keys))
}

impl App {
    pub(crate) fn model_diff(&self, args: &Value) -> Result<Value> {
        let epsilon = args["epsilon"].as_f64().unwrap_or(1e-6);
        let limit = args["limit"].as_u64().unwrap_or(32);
        let mask = args["mask"] == true;
        ensure!((0.0..=1.0).contains(&epsilon), "Use epsilon 0..1");
        ensure!(limit <= 256, "Use limit 0..256");
        for (a, b) in [
            ("animations", "target_animations"),
            ("texture", "target_texture"),
        ] {
            ensure!(
                args.get(a).is_some() == args.get(b).is_some(),
                "Provide both {a} and {b}"
            );
        }
        let source = text(args, "source")?;
        let target = text(args, "target")?;
        let bbmodel = source.ends_with(".bbmodel");
        ensure!(
            bbmodel == target.ends_with(".bbmodel"),
            "Expected matching model formats"
        );
        let mut report = Report {
            epsilon,
            limit: limit as usize,
            count: 0,
            changes: Vec::new(),
            counts: CATEGORIES
                .into_iter()
                .map(|category| (category, Counts::default()))
                .collect(),
        };
        let (format, totals, mut result) = if bbmodel {
            ensure!(
                args.get("texture").is_none() && args.get("animations").is_none(),
                "BBModel comparison uses only embedded textures and animations"
            );
            let load = |path: &str| -> Result<Project> {
                let doc = self.read_json(path)?;
                ensure!(
                    model_format(&doc)? == "bbmodel",
                    "Expected a BBModel project"
                );
                project(doc)
            };
            let (totals, result) = report.projects(load(source)?, load(target)?, mask)?;
            ("bbmodel", totals, result)
        } else {
            ensure!(
                !mask || args.get("texture").is_some(),
                "Mask requires two textures"
            );
            let a = self.read_geometry(source)?;
            let format = model_format(&a)?;
            ensure!(
                matches!(format, "geckolib" | "java"),
                "Expected GeckoLib or Java geometry or a .bbmodel project"
            );
            let b = self.read_geometry(target)?;
            ensure!(
                format == model_format(&b)?,
                "Expected matching model formats"
            );
            let mut totals = report.models(a, b, format == "java")?;
            if let Some(source) = args["animations"].as_str() {
                ensure!(
                    format == "geckolib",
                    "Animation files require GeckoLib geometry"
                );
                report.animations(
                    self.read_json(source)?,
                    self.read_json(text(args, "target_animations")?)?,
                    &mut totals,
                )?;
            }
            let result = if let Some(source) = args["texture"].as_str() {
                let read = |name: &str| texture::decode(&self.read(name, &["png"])?);
                report.texture(read(source)?, read(text(args, "target_texture")?)?, mask)?
            } else {
                json!({})
            };
            (format, totals, result)
        };
        result["format"] = json!(format);
        result["equal"] = json!(report.count == 0);
        result["epsilon"] = json!(epsilon);
        result["source"] = json!(totals[0]);
        result["target"] = json!(totals[1]);
        result["counts"] = json!(report.counts);
        result["change_count"] = json!(report.count);
        result["truncated"] = json!(report.count > report.changes.len());
        result["changes"] = Value::Array(report.changes);
        Ok(result)
    }
}

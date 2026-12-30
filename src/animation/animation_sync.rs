use crate::{
    App,
    animation::animation_check::sample_vector,
    storage::{json_bytes, text},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const TICKS: u64 = 100_000_000;
const KEY_LIMIT: usize = 200_000;

pub(crate) fn valid_label(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.encode_utf16().count() <= 160
            && !name.contains(['/', '\\'])
            && !name.chars().any(char::is_control)
            && !matches!(name, "__proto__" | "constructor" | "prototype"),
        "Invalid animation or bone name"
    );
    Ok(())
}

fn ticks(seconds: f64) -> Result<u64> {
    let value = seconds * TICKS as f64;
    ensure!(
        (0.0..=(1_u64 << 52) as f64).contains(&value) && (value - value.round()).abs() <= 0.0001,
        "Expected nonnegative time with at most eight decimal places"
    );
    Ok(value.round() as u64)
}

fn read_clip(mut data: Value, name: &str) -> Result<(u64, Map<String, Value>)> {
    valid_label(name)?;
    ensure!(
        data.get("format_version").is_none() || data["format_version"] == "1.8.0",
        "Expected GeckoLib animation format 1.8.0"
    );
    let clip = data["animations"]
        .get_mut(name)
        .with_context(|| format!("Missing clip {name}"))?;
    ensure!(clip["loop"] == true, "Expected loop=true on {name}");
    for property in clip
        .as_object()
        .context("Expected an animation object")?
        .keys()
    {
        ensure!(
            matches!(property.as_str(), "animation_length" | "loop" | "bones"),
            "Unsupported property {property} in {name}"
        );
    }
    let length = ticks(
        clip["animation_length"]
            .as_f64()
            .context("Missing animation_length")?,
    )?;
    ensure!(length > 0, "Expected positive animation_length");
    let bones = clip["bones"]
        .as_object_mut()
        .filter(|v| !v.is_empty())
        .context("Expected bones")?;
    Ok((length, std::mem::take(bones)))
}

fn repeat_channel(
    channel: &str,
    track: &Value,
    length: u64,
    repeats: u64,
    remaining: &mut usize,
) -> Result<Value> {
    ensure!(
        matches!(channel, "rotation" | "position" | "scale"),
        "Unsupported channel {channel}"
    );
    let keys = track
        .as_object()
        .filter(|v| v.len() >= 2)
        .context("Expected timed XYZ keyframes")?;
    let repeats = usize::try_from(repeats)?;
    ensure!(
        (keys.len() - 1) <= remaining.saturating_sub(1) / repeats,
        "Too many synchronized keys"
    );
    *remaining -= (keys.len() - 1) * repeats + 1;
    let mut frames = BTreeMap::new();
    for (time, key) in keys {
        let tick = ticks(time.parse().context("Invalid key time")?)?;
        ensure!(tick <= length, "Key outside animation_length");
        ensure!(
            key.as_object().is_none_or(|obj| obj.len() == 1),
            "Unsupported keyframe attributes"
        );
        let vector = sample_vector(key, channel).context("Expected numeric vector XYZ")?;
        ensure!(
            frames.insert(tick, vector).is_none(),
            "Repeated key time {time}"
        );
    }
    let first = frames.get(&0).context("Missing key at time 0")?;
    let last = frames
        .get(&length)
        .context("Missing key at animation_length")?;
    let mut shift = [0.; 3];
    for axis in 0..3 {
        let delta = last[axis] - first[axis];
        if channel == "rotation" {
            shift[axis] = (delta / 360.).round() * 360.;
        }
        ensure!(
            (delta - shift[axis]).abs() <= 1e-5,
            "Open loop on {channel}, axis {axis}"
        );
    }
    let mut output = Map::new();
    for cycle in 0..repeats {
        for (&tick, vector) in &frames {
            if cycle > 0 && tick == 0 {
                continue;
            }
            let t = length * cycle as u64 + tick;
            let time = format!("{}.{:08}", t / TICKS, t % TICKS);
            let value: [f64; 3] = std::array::from_fn(|i| vector[i] + shift[i] * cycle as f64);
            ensure!(value.iter().all(|v| v.is_finite()), "Rotation overflow");
            output.insert(time, json!({"vector": value}));
        }
    }
    Ok(Value::Object(output))
}

impl App {
    pub(crate) fn animation_sync(&self, args: &Value) -> Result<Value> {
        let name = text(args, "animation")?;
        let file = text(args, "out")?;
        self.path(file, &["json"], false)?;
        let source = read_clip(self.read_json(text(args, "source")?)?, name)?;
        let overlay = read_clip(self.read_json(text(args, "overlay")?)?, text(args, "clip")?)?;
        let length = source.0.max(overlay.0);
        ensure!(
            length.is_multiple_of(source.0.min(overlay.0)),
            "Clip periods must be integer multiples"
        );
        let mut report = json!({
            "format":"animations", "file":file, "animation":name,
            "animation_length":length as f64 / TICKS as f64,
            "source_repeats":length/source.0, "overlay_repeats":length/overlay.0
        });
        let mut bones = Map::new();
        let mut remaining = KEY_LIMIT;
        for (period, tracks) in [source, overlay] {
            for (bone, channels) in tracks {
                valid_label(&bone)?;
                let channels = channels
                    .as_object()
                    .filter(|c| !c.is_empty())
                    .context("Expected nonempty bone channels")?;
                let dest = bones.entry(&bone).or_insert_with(|| json!({}));
                for (channel, track) in channels {
                    ensure!(
                        dest.get(channel).is_none(),
                        "Conflicting channel {bone}.{channel}"
                    );
                    dest[channel] =
                        repeat_channel(channel, track, period, length / period, &mut remaining)
                            .with_context(|| format!("{bone}.{channel}"))?;
                }
            }
        }
        report["bones"] = json!(bones.len());
        report["keyframes"] = json!(KEY_LIMIT - remaining);
        let mut output = json!({"format_version":"1.8.0", "animations":{
            (name): {"animation_length":report["animation_length"],"loop":true}
        }});
        output["animations"][name]["bones"] = Value::Object(bones);
        self.write(file, &["json"], &json_bytes(&output)?)?;
        Ok(report)
    }
}

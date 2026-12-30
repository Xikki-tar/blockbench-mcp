use crate::{
    App,
    animation::animation_check::sample_vector,
    storage::{json_bytes, text},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

struct Sample<'a> {
    key: &'a str,
    time: f64,
    xyz: [f64; 3],
}

fn read_samples<'a>(track: &'a Value, channel: &str) -> Option<Vec<Sample<'a>>> {
    let keys = track.as_object()?;
    let mut samples = Vec::with_capacity(keys.len());
    for (key, value) in keys {
        let time = key.parse::<f64>().ok()?;
        if !time.is_finite()
            || time < 0.
            || value.as_object().is_some_and(|fields| fields.len() != 1)
        {
            return None;
        }
        samples.push(Sample {
            key,
            time,
            xyz: sample_vector(value, channel)?,
        });
    }
    samples.sort_by(|a, b| a.time.total_cmp(&b.time));
    if samples.windows(2).any(|p| p[0].time >= p[1].time) {
        return None;
    }
    Some(samples)
}

fn reduce_keys(
    samples: &[Sample<'_>],
    bound: f64,
    rotation: bool,
    budget: &mut usize,
) -> Option<(Vec<String>, f64)> {
    let n = samples.len();
    if n <= 2 {
        return Some((Vec::new(), 0.));
    }
    let mut paths = vec![(usize::MAX, 0); n];
    paths[0] = (1, 0);
    for (i, start) in samples.iter().enumerate().take(n - 1) {
        let mut low = [f64::NEG_INFINITY; 3];
        let mut high = [f64::INFINITY; 3];
        for (j, end) in samples.iter().enumerate().skip(i + 1) {
            *budget = budget.checked_sub(1)?;
            let dt = end.time - start.time;
            let mut fits = true;
            let mut stop = false;
            for k in 0..3 {
                let delta = end.xyz[k] - start.xyz[k];
                let slope = delta / dt;
                if !slope.is_finite() {
                    return None;
                }
                if rotation && j > i + 1 {
                    let previous = samples[j - 1].xyz[k];
                    let reverses = (previous > start.xyz[k] && end.xyz[k] < previous)
                        || (previous < start.xyz[k] && end.xyz[k] > previous);
                    if reverses || delta.abs() >= 180. {
                        stop = true;
                        fits = false;
                        break;
                    }
                }
                if slope < low[k] || slope > high[k] {
                    fits = false;
                }
                low[k] = low[k].max((delta - bound) / dt);
                high[k] = high[k].min((delta + bound) / dt);
                stop |= low[k] > high[k];
            }
            if fits && paths[j].0 > paths[i].0 + 1 {
                paths[j] = (paths[i].0 + 1, i);
            }
            if stop {
                break;
            }
        }
        if paths[n - 1].0 == 2 {
            break;
        }
    }
    let mut remove = Vec::new();
    let mut worst = 0_f64;
    let mut j = n - 1;
    while j > 0 {
        let i = paths[j].1;
        let (start, end) = (&samples[i], &samples[j]);
        for sample in &samples[i + 1..j] {
            let at = (sample.time - start.time) / (end.time - start.time);
            for k in 0..3 {
                let actual = start.xyz[k] + (end.xyz[k] - start.xyz[k]) * at;
                let error = (sample.xyz[k] - actual).abs();
                if !error.is_finite() || error > bound {
                    return None;
                }
                worst = worst.max(error);
            }
            remove.push(sample.key.to_owned());
        }
        j = i;
    }
    Some((remove, worst))
}

impl App {
    pub(crate) fn animation_reduce(&self, args: &Value) -> Result<Value> {
        let mut data = self.read_json(text(args, "source")?)?;
        let name = text(args, "animation")?;
        let out = text(args, "out")?;
        let bones = data
            .get_mut("animations")
            .and_then(|v| v.get_mut(name))
            .and_then(|clip| clip.get_mut("bones"))
            .and_then(Value::as_object_mut)
            .filter(|v| !v.is_empty())
            .context("Expected a GeckoLib clip with bones")?;
        let mut preserve = BTreeSet::new();
        if let Some(keys) = args["preserve"].as_array() {
            ensure!(keys.len() <= 4096, "Use at most 4096 preserved bones");
            for key in keys {
                let bone = key.as_str().context("Expected preserved bone name")?;
                ensure!(bones.contains_key(bone), "Unknown preserved bone {bone}");
                preserve.insert(bone);
            }
        }
        let mut budget = 32_000_000;
        let mut before = 0;
        let mut removed = 0;
        let mut skipped = 0;
        let mut max_error = json!({});
        for channel in ["position", "rotation", "scale"] {
            let bound = args[channel].as_f64();
            if let Some(value) = bound {
                ensure!(value >= 0., "Expected nonnegative {channel} tolerance");
                max_error[channel] = json!(0.);
            }
            let mut worst = 0_f64;
            for (bone, tracks) in bones.iter_mut() {
                let Some(track) = tracks.get_mut(channel) else {
                    continue;
                };
                let timed = track.as_object().filter(|v| !v.contains_key("vector"));
                before += timed.map_or(1, |v| v.len());
                let Some(value) = bound else {
                    continue;
                };
                if preserve.contains(bone.as_str()) {
                    continue;
                }
                if timed.is_none() {
                    skipped += usize::from(sample_vector(track, channel).is_none());
                    continue;
                }
                let Some((remove, error)) = read_samples(track, channel)
                    .and_then(|s| reduce_keys(&s, value, channel == "rotation", &mut budget))
                else {
                    skipped += 1;
                    continue;
                };
                worst = worst.max(error);
                removed += remove.len();
                let keys = track.as_object_mut().context("Invalid track")?;
                for time in remove {
                    keys.remove(&time);
                }
            }
            if bound.is_some() {
                max_error[channel] = json!(worst);
            }
        }
        ensure!(
            max_error.as_object().is_some_and(|v| !v.is_empty()),
            "Supply position, rotation or scale tolerance"
        );
        self.write(out, &["json"], &json_bytes(&data)?)?;
        Ok(
            json!({"file":out,"animation":name,"input_keys":before,"keyframes":before-removed,
            "removed":removed,"max_error":max_error,"skipped_channels":skipped}),
        )
    }
}

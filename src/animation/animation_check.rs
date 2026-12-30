use crate::{App, storage::text};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

struct Diagnostics {
    limit: usize,
    count: usize,
    issues: Vec<Value>,
}

pub(crate) fn sample_vector(sample: &Value, channel: &str) -> Option<[f64; 3]> {
    let value = if let Some(fields) = sample.as_object() {
        for (name, value) in fields {
            match name.as_str() {
                "vector" => {}
                "easing" | "lerp_mode" if value.is_string() => {}
                "easingArgs"
                    if value
                        .as_array()
                        .is_some_and(|args| args.iter().all(Value::is_number)) => {}
                _ => return None,
            }
        }
        fields.get("vector")?
    } else {
        sample
    };
    if channel == "scale"
        && let Some(n) = value.as_f64()
    {
        return Some([n; 3]);
    }
    let [x, y, z] = value.as_array()?.as_slice() else {
        return None;
    };
    Some([x.as_f64()?, y.as_f64()?, z.as_f64()?])
}

impl Diagnostics {
    fn issue(&mut self, kind: &str, bone: &str, channel: &str, detail: Value) {
        self.count += 1;
        if self.issues.len() < self.limit {
            self.issues.push(json!({
                "type":kind,
                "bone":bone.chars().take(128).collect::<String>(),
                "channel":channel.chars().take(64).collect::<String>(),
                "detail":detail
            }));
        }
    }

    fn check_channel(
        &mut self,
        bone: &str,
        channel: &str,
        track: &Value,
        duration: Option<f64>,
    ) -> usize {
        if !matches!(channel, "rotation" | "position" | "scale") {
            self.issue("unsupported_channel", bone, channel, Value::Null);
            return 0;
        }
        if !track.is_object() || track.get("vector").is_some() {
            if sample_vector(track, channel).is_none() {
                self.issue("unsupported_value", bone, channel, Value::Null);
            }
            return 1;
        }
        let keys = track.as_object().unwrap();
        if keys.is_empty() {
            self.issue("empty_channel", bone, channel, Value::Null);
            return 0;
        }
        let mut times = BTreeSet::new();
        let mut first = (f64::INFINITY, [0.; 3]);
        let mut last = (f64::NEG_INFINITY, [0.; 3]);
        let previous = self.count;
        for (key, sample) in keys {
            let Some(time) = key.parse::<f64>().ok().filter(|n| n.is_finite()) else {
                self.issue(
                    "invalid_time",
                    bone,
                    channel,
                    json!(key.chars().take(64).collect::<String>()),
                );
                continue;
            };
            if time < 0. || duration.is_some_and(|length| time > length) {
                self.issue("time_out_of_bounds", bone, channel, json!(time));
            }
            if !times.insert(if time == 0. { 0 } else { time.to_bits() }) {
                self.issue("duplicate_time", bone, channel, json!(time));
            }
            let Some(vector) = sample_vector(sample, channel) else {
                self.issue("unsupported_value", bone, channel, json!(time));
                continue;
            };
            if time < first.0 {
                first = (time, vector);
            }
            if time > last.0 {
                last = (time, vector);
            }
        }
        if self.count == previous {
            let mismatch = first.1.into_iter().zip(last.1).any(|(start, end)| {
                let delta = if channel == "rotation" {
                    (end.rem_euclid(360.) - start.rem_euclid(360.) + 180.).rem_euclid(360.) - 180.
                } else {
                    end - start
                };
                delta.abs() > 1e-5
            });
            if mismatch {
                self.issue(
                    "seam",
                    bone,
                    channel,
                    json!({"start":first.1,"end":last.1,"times":[first.0,last.0]}),
                );
            }
        }
        keys.len()
    }
}

impl App {
    pub(crate) fn animation_check(&self, args: &Value) -> Result<Value> {
        let source = text(args, "source")?;
        let name = text(args, "animation")?;
        let limit = args["limit"].as_u64().unwrap_or(20);
        ensure!((1..=100).contains(&limit), "Use limit 1..100");
        let document = self.read_json(source)?;
        let clip = document["animations"]
            .get(name)
            .context("Animation not found")?;
        let mut check = Diagnostics {
            limit: limit as usize,
            count: 0,
            issues: vec![],
        };
        let looping = clip["loop"] == true;
        let duration = clip["animation_length"].as_f64().filter(|t| *t > 0.);
        if !looping {
            check.issue("non_looping", "", "", Value::Null);
        }
        if duration.is_none() {
            check.issue("invalid_duration", "", "", Value::Null);
        }
        for field in [
            "anim_time_update",
            "blend_weight",
            "start_delay",
            "loop_delay",
        ] {
            if clip.get(field).is_some() {
                check.issue("unsupported_timing", "", field, Value::Null);
            }
        }
        let bones = clip["bones"].as_object();
        if bones.is_none_or(|bones| bones.is_empty()) {
            check.issue("missing_bones", "", "", Value::Null);
        }
        let mut channels = 0;
        let mut keyframes = 0;
        for (bone, tracks) in bones.into_iter().flatten() {
            let Some(tracks) = tracks.as_object().filter(|v| !v.is_empty()) else {
                check.issue("invalid_bone", bone, "", Value::Null);
                continue;
            };
            channels += tracks.len();
            for (channel, track) in tracks {
                keyframes += check.check_channel(bone, channel, track, duration);
            }
        }
        Ok(json!({
            "ok":check.count == 0, "animation":name, "loop":looping, "animation_length":duration,
            "bones":bones.map_or(0, |v| v.len()), "channels":channels, "keyframes":keyframes,
            "issue_count":check.count, "issues":check.issues, "truncated":check.count > check.limit
        }))
    }
}

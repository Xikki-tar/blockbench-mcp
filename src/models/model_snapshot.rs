use crate::{
    App, LIMIT,
    storage::{model_format, text},
    texture,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

const VERSION: &str = "0.1.0";
const MANIFEST: &str = "manifest.json";
const MANIFEST_LIMIT: usize = 16 * 1024;
const TOTAL_LIMIT: usize = 3 * LIMIT;
const ASSETS: [&str; 4] = ["texture", "emission", "animations", "project"];
type Payload = Vec<(String, Vec<u8>)>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    role: String,
    file: String,
    bytes: usize,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    format: String,
    files: Vec<Entry>,
}

fn asset_name(role: &str, format: &str) -> Result<&'static str> {
    match (role, format) {
        ("model", "geckolib") => Ok("model.geo.json"),
        ("model", "java") => Ok("model.json"),
        ("model", "bbmodel") => Ok("model.bbmodel"),
        ("project", "geckolib" | "java") => Ok("project.bbmodel"),
        ("texture", _) => Ok("texture.png"),
        ("emission", _) => Ok("emission.png"),
        ("animations", _) => Ok("model.animation.json"),
        _ => bail!("Unsupported snapshot file role or model format"),
    }
}

fn asset_format(role: &str, bytes: &[u8]) -> Result<&'static str> {
    if matches!(role, "texture" | "emission") {
        texture::decode(bytes).with_context(|| format!("Invalid snapshot {role} PNG"))?;
        return Ok("png");
    }
    let raw = bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes);
    let doc: Value = serde_json::from_slice(raw).context("Invalid snapshot JSON")?;
    let format = model_format(&doc)?;
    ensure!(
        matches!(
            (role, format),
            ("model", "java" | "geckolib" | "bbmodel")
                | ("project", "bbmodel")
                | ("animations", "animations")
        ),
        "Wrong JSON type for snapshot {role}"
    );
    Ok(format)
}

fn add_bytes(total: &mut usize, bytes: usize) -> Result<()> {
    ensure!(
        (1..=LIMIT).contains(&bytes),
        "Expected a nonempty snapshot file of at most 32 MiB"
    );
    ensure!(bytes <= TOTAL_LIMIT - *total, "Snapshot exceeds 96 MiB");
    *total += bytes;
    Ok(())
}

impl Manifest {
    fn check(&self) -> Result<BTreeSet<&'static str>> {
        ensure!(self.version == VERSION, "Unsupported snapshot version");
        ensure!(
            (1..=ASSETS.len() + 1).contains(&self.files.len()),
            "Invalid snapshot file count"
        );
        let primary = asset_name("model", &self.format)?;
        let mut names = BTreeSet::from([MANIFEST]);
        let mut total = 0;
        for entry in &self.files {
            let name = asset_name(&entry.role, &self.format)?;
            ensure!(
                name == entry.file && names.insert(name),
                "Unexpected or duplicate snapshot filename"
            );
            ensure!(
                entry.sha256.len() == 64
                    && entry
                        .sha256
                        .bytes()
                        .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')),
                "Expected a lowercase SHA-256 digest"
            );
            add_bytes(&mut total, entry.bytes)?;
        }
        ensure!(names.contains(primary), "Snapshot is missing the model");
        Ok(names)
    }
}

impl App {
    fn collect_snapshot(&self, args: &Value) -> Result<(Manifest, Payload)> {
        let mut manifest = Manifest {
            version: VERSION.to_owned(),
            format: String::new(),
            files: Vec::new(),
        };
        let mut payload = Vec::new();
        let mut total = 0;
        for role in std::iter::once("model").chain(ASSETS) {
            let input = if role == "model" {
                text(args, "source")?
            } else if let Some(path) = args[role].as_str() {
                path
            } else {
                continue;
            };
            let extensions: &[&str] = match role {
                "model" => &["json", "bbmodel"],
                "project" => &["bbmodel"],
                "animations" => &["json"],
                _ => &["png"],
            };
            let bytes = self.read(input, extensions)?;
            add_bytes(&mut total, bytes.len())?;
            let format = asset_format(role, &bytes)?;
            if role == "model" {
                ensure!(
                    (format == "bbmodel") == input.ends_with(".bbmodel"),
                    "Expected the source extension to match the model type"
                );
                manifest.format = format.to_owned();
            }
            let name = asset_name(role, &manifest.format)?;
            manifest.files.push(Entry {
                role: role.to_owned(),
                file: name.to_owned(),
                bytes: bytes.len(),
                sha256: format!("{:x}", Sha256::digest(&bytes)),
            });
            payload.push((name.to_owned(), bytes));
        }
        manifest.check()?;
        let mut data = serde_json::to_vec_pretty(&manifest)?;
        data.push(b'\n');
        ensure!(
            data.len() <= MANIFEST_LIMIT,
            "Snapshot manifest exceeds 16 KiB"
        );
        payload.push((MANIFEST.to_owned(), data));
        Ok((manifest, payload))
    }

    fn verify_snapshot(&self, source: &str, keep: bool) -> Result<(Manifest, Payload)> {
        let root = self.path(source, &[], false)?;
        ensure!(root.is_dir(), "Expected a snapshot directory");
        let path = format!("{source}/{MANIFEST}");
        let manifest_path = self.path(&path, &["json"], false)?;
        ensure!(
            manifest_path.metadata()?.len() <= MANIFEST_LIMIT as u64,
            "Snapshot manifest exceeds 16 KiB"
        );
        let data = self.read(&path, &["json"])?;
        ensure!(
            data.len() <= MANIFEST_LIMIT,
            "Snapshot manifest exceeds 16 KiB"
        );
        let manifest: Manifest =
            serde_json::from_slice(&data).context("Invalid snapshot manifest")?;
        let mut names = manifest.check()?;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            ensure!(
                entry.file_type()?.is_file()
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| names.remove(name)),
                "Unexpected file, subdirectory or symlink in snapshot"
            );
        }
        ensure!(names.is_empty(), "Snapshot is missing a required file");
        let mut payload = Vec::new();
        for entry in &manifest.files {
            let file = asset_name(&entry.role, &manifest.format)?;
            let bytes = self.read(&format!("{source}/{file}"), &["json", "bbmodel", "png"])?;
            ensure!(
                entry.bytes == bytes.len(),
                "Unexpected snapshot size for {file}"
            );
            ensure!(
                entry.sha256 == format!("{:x}", Sha256::digest(&bytes)),
                "SHA-256 mismatch for {file}"
            );
            let format = asset_format(&entry.role, &bytes)?;
            ensure!(
                entry.role != "model" || format == manifest.format,
                "Snapshot model format mismatch"
            );
            if keep {
                payload.push((file.to_owned(), bytes));
            }
        }
        Ok((manifest, payload))
    }

    pub(crate) fn model_snapshot(&self, args: &Value) -> Result<Value> {
        let mode = text(args, "mode")?;
        let source = text(args, "source")?;
        let create = mode == "create";
        let restore = mode == "restore";
        ensure!(
            create || restore || mode == "verify",
            "Invalid snapshot mode"
        );
        ensure!(
            create || ASSETS.iter().all(|key| args.get(*key).is_none()),
            "Only create accepts extra snapshot assets"
        );
        ensure!(
            (create || restore) == args.get("out").is_some(),
            "Provide out only for create and restore"
        );
        let out = args["out"].as_str();
        if let Some(folder) = out {
            let dest = self.path(folder, &[], false)?;
            ensure!(
                !dest.exists(),
                "Output already exists. Choose a new folder."
            );
            ensure!(
                !restore || !dest.starts_with(self.path(source, &[], false)?),
                "Restore outside the snapshot directory"
            );
        }
        let (manifest, payload) = if create {
            self.collect_snapshot(args)?
        } else {
            self.verify_snapshot(source, restore)?
        };
        let snapshot = if create { text(args, "out")? } else { source };
        let mut result = if let Some(folder) = out {
            for (file, _) in &payload {
                self.path(&format!("{folder}/{file}"), &[], false)?;
            }
            self.folder(folder, payload)?
        } else {
            json!({})
        };
        result["mode"] = json!(mode);
        result["ok"] = json!(true);
        result["format"] = json!(manifest.format);
        result["manifest"] = json!(Path::new(snapshot).join(MANIFEST));
        result["total_bytes"] = json!(manifest.files.iter().map(|item| item.bytes).sum::<usize>());
        result["entries"] = json!(manifest.files);
        Ok(result)
    }
}

use crate::{App, LIMIT};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

pub fn text<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("Missing or empty {key}"))
}

pub fn json_bytes(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    ensure!(bytes.len() < LIMIT, "JSON file exceeds limit");
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn model_format(doc: &Value) -> Result<&'static str> {
    if doc["minecraft:geometry"].is_array() {
        Ok("geckolib")
    } else if doc["animations"].is_object() {
        Ok("animations")
    } else if doc["meta"]["model_format"].is_string() {
        Ok("bbmodel")
    } else if doc["elements"].is_array() {
        Ok("java")
    } else {
        bail!("Expected Java block, GeckoLib geometry, animation or .bbmodel JSON")
    }
}

impl App {
    fn path(&self, name: &str, ext: &[&str], create: bool) -> Result<PathBuf> {
        let rel = Path::new(name);
        ensure!(
            name.len() <= 1024
                && !name.is_empty()
                && rel.components().all(|c| matches!(c, Component::Normal(_))),
            "Use a relative workspace path without .."
        );
        if !ext.is_empty() {
            ensure!(
                ext.contains(&rel.extension().and_then(|v| v.to_str()).unwrap_or_default()),
                "Expected extension: {ext:?}"
            );
        }
        let mut path = self.root.clone();
        for part in rel.components() {
            path.push(part);
            ensure!(!path.is_symlink(), "Symlink paths are not permitted");
            if create && path != self.root.join(rel) && !path.exists() {
                fs::create_dir(&path)?;
            }
        }
        Ok(path)
    }

    pub fn read(&self, name: &str, ext: &[&str]) -> Result<Vec<u8>> {
        let path = self.path(name, ext, false)?;
        ensure!(path.is_file(), "File not found in workspace: {name}");
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= LIMIT, "File exceeds 32 MiB");
        Ok(bytes)
    }

    pub fn read_json(&self, name: &str) -> Result<Value> {
        let data = self.read(name, &["json", "bbmodel"])?;
        let doc = serde_json::from_slice(data.strip_prefix(&[239, 187, 191]).unwrap_or(&data))
            .context("Invalid JSON model")?;
        model_format(&doc)?;
        Ok(doc)
    }

    pub fn stage(
        &self,
        name: &str,
        ext: &[&str],
        bytes: &[u8],
    ) -> Result<(tempfile::NamedTempFile, PathBuf)> {
        let path = self.path(name, ext, true)?;
        ensure!(
            !path.exists(),
            "Output already exists. Choose a new filename."
        );
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        file.write_all(bytes)?;
        Ok((file, path))
    }

    pub fn write(&self, name: &str, ext: &[&str], bytes: &[u8]) -> Result<()> {
        let (file, path) = self.stage(name, ext, bytes)?;
        file.persist_noclobber(path)
            .context("Cannot save. Choose a new filename if it already exists")?;
        Ok(())
    }

    pub fn folder(&self, name: &str, files: Vec<(String, Vec<u8>)>) -> Result<Value> {
        let dest = self.path(name, &[], true)?;
        ensure!(
            !dest.exists(),
            "Output already exists. Choose a new folder."
        );
        let parent = dest.parent().unwrap();
        let temp = tempfile::tempdir_in(parent)?;
        let mut list = vec![];
        for (file, bytes) in files {
            let path = Path::new(&file);
            ensure!(
                path.components().count() == 1
                    && matches!(path.components().next(), Some(Component::Normal(_))),
                "Unsafe output filename"
            );
            fs::File::create_new(temp.path().join(path))?.write_all(&bytes)?;
            list.push(format!("{name}/{file}"));
        }
        ensure!(!list.is_empty(), "Nothing to export");
        fs::create_dir(&dest).context("Cannot reserve export directory")?;
        if let Err(e) = fs::rename(temp.path(), &dest) {
            let _ = fs::remove_dir(&dest);
            return Err(e.into());
        }
        let _ = temp.keep();
        Ok(json!({"files":list}))
    }
}

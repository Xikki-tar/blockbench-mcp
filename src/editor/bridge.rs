use crate::{App, LIMIT};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::FileTypeExt, net::UnixStream},
    path::PathBuf,
    time::Duration,
};

impl App {
    fn sockets(&self) -> Vec<PathBuf> {
        if let Some(path) = &self.socket {
            return vec![path.clone()];
        }
        let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
            return vec![];
        };
        let mut list = Vec::new();
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        for base in [
            home.join(".var/app/net.blockbench.Blockbench/config"),
            config,
        ] {
            let dir = base.join("Blockbench/bb_mcp");
            if let Ok(files) = fs::read_dir(dir) {
                for file in files.flatten() {
                    let path = file.path();
                    if path.extension().is_some_and(|s| s == "sock")
                        && file.file_type().is_ok_and(|v| v.is_socket())
                    {
                        list.push(path);
                    }
                }
            }
        }
        list.sort();
        list.dedup();
        list
    }

    pub fn status(&self) -> Value {
        let mut editors = vec![];
        let mut errors = vec![];
        for path in self.sockets() {
            match exchange(&path, "status", &json!({})) {
                Ok(data) => editors.push(data),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        let converter = self.converter.as_ref().is_none_or(|file| file.is_file());
        let converter_source = if self.converter.is_some() {
            "external"
        } else {
            "bundled"
        };
        let mut offline = vec![
            "animation_check",
            "animation_reduce",
            "animation_sync",
            "encode_animation",
            "mesh_build",
            "mesh_check",
            "mesh_render",
            "mesh_export",
            "uv_check",
            "uv_pack",
            "uv_preview",
            "texture",
            "texture_audit",
            "model_check",
            "model_snapshot",
            "motion_check",
            "uv_pick",
            "render_offline",
            "model_diff",
            "collision_check",
            "collision_shape",
            "model_read",
            "model_save",
            "project_copy",
        ];
        if converter {
            offline.push("pixel_convert");
        }
        json!({
            "version": env!("CARGO_PKG_VERSION"), "workspace": self.root,
            "connected": !editors.is_empty(), "editors": editors, "errors": errors,
            "offline": offline, "converter": converter, "converter_source": converter_source,
            "auto_open": self.auto_open
        })
    }

    pub fn editor(&self, action: &str, args: &Value) -> Result<Value> {
        let chosen = args["instance"].as_u64();
        let mut available = vec![];
        for path in self.sockets() {
            if self.socket.is_none()
                && chosen.is_some_and(|n| {
                    path.file_stem().and_then(|s| s.to_str()) != Some(&n.to_string())
                })
            {
                continue;
            }
            if let Ok(conn) = UnixStream::connect(&path) {
                available.push(conn);
            }
        }
        match available.len() {
            0 if action == "project_open"
                && args["auto_open"] == true
                && self.socket.is_none()
                && chosen.is_none() =>
            {
                self.launch_editor(args)
            }
            0 => bail!(
                "Blockbench is not connected. Load plugin/blockbench_mcp.js in Blockbench desktop, then call status."
            ),
            1 => communicate(available.pop().unwrap(), action, args),
            _ => bail!("Multiple Blockbench windows. Pass instance from status."),
        }
    }
}

fn exchange(path: &std::path::Path, action: &str, params: &Value) -> Result<Value> {
    let socket =
        UnixStream::connect(path).with_context(|| format!("Connect to {}", path.display()))?;
    communicate(socket, action, params)
}

fn communicate(mut socket: UnixStream, action: &str, params: &Value) -> Result<Value> {
    let timeout = Duration::from_secs(if action == "status" { 2 } else { 22 });
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    let blob = serde_json::to_vec(&json!({"protocol":1,"action":action,"params":params}))?;
    ensure!(blob.len() <= LIMIT, "Editor request exceeds 32 MiB");
    socket.write_all(&blob)?;
    socket.write_all(b"\n")?;
    let mut bytes = Vec::new();
    BufReader::new(socket.take((LIMIT + 1) as u64)).read_until(b'\n', &mut bytes)?;
    ensure!(
        bytes.len() <= LIMIT && bytes.ends_with(b"\n"),
        "Incomplete or oversized editor response"
    );
    let mut packet: Value = serde_json::from_slice(&bytes)?;
    ensure!(packet["protocol"] == 1, "Plugin protocol mismatch");
    if packet["ok"] != true {
        bail!(
            "{}",
            packet["error"]
                .as_str()
                .unwrap_or("Editor rejected request")
        )
    }
    Ok(packet["result"].take())
}

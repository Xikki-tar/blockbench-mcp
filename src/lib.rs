mod animation;
mod editor;
mod mesh;
mod models;
mod render;
mod scene;
mod server;
mod storage;
pub mod texture;
mod uv;

use anyhow::{Context, Result, bail};
use editor::plugins;
use serde_json::{Value, json};
use server::{protocol, schema};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const LIMIT: usize = 32 * 1024 * 1024;

pub use storage::{json_bytes, text};
pub use uv::{audit_bitmap, crop_cube};

pub struct App {
    root: PathBuf,
    socket: Option<PathBuf>,
    converter: Option<PathBuf>,
    auto_open: bool,
    plugin_cache: std::cell::RefCell<Option<plugins::PluginCatalog>>,
}

impl App {
    pub fn workspace(root: PathBuf) -> Result<Self> {
        let root = root.canonicalize().context("Workspace must exist")?;
        anyhow::ensure!(root.is_dir(), "Not a workspace directory");
        Ok(Self {
            root,
            socket: None,
            converter: None,
            auto_open: false,
            plugin_cache: Default::default(),
        })
    }
}

fn cli_output(line: &str) -> Result<()> {
    let mut output = io::stdout().lock();
    match writeln!(output, "{line}").and_then(|_| output.flush()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}

pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut root = std::env::current_dir()?;
    let mut socket = None;
    let mut converter = None;
    let mut auto_open = false;
    let mut mode = String::from("serve");
    while let Some(flag) = args.next() {
        match flag.to_str().context("Expected an option")? {
            "--workspace" => root = PathBuf::from(args.next().context("Expected workspace path")?),
            "--auto-open" => auto_open = true,
            "--converter" => {
                let script = PathBuf::from(args.next().context("Expected converter script path")?);
                anyhow::ensure!(
                    script.is_absolute() && script.extension().is_some_and(|ext| ext == "py"),
                    "Specify an absolute .py path for the trusted converter"
                );
                converter = Some(script)
            }
            "--socket" => {
                socket = Some(PathBuf::from(args.next().context("Expected socket path")?))
            }
            "--version" | "-V" => {
                return cli_output(concat!("blockbench_mcp ", env!("CARGO_PKG_VERSION")));
            }
            "--help" | "-h" => {
                return cli_output(
                    "blockbench_mcp [--workspace DIR] [--socket PATH] [--auto-open] [--converter /path/to/pixel_art_converter_v4.py] [serve | tools | call TOOL [JSON]]\nDefault: MCP stdio. With call, JSON may also come from stdin. Files use paths relative to DIR.\n--auto-open shows model_save, mesh_build, project_copy and uv_pack results in Blockbench. Override per call with auto_open. model_read and export require explicit auto_open=true.\npixel_convert uses the bundled script with python3 -I and Pillow. Use --converter for a trusted override.",
                );
            }
            s @ ("serve" | "tools" | "call") => {
                mode = s.to_owned();
                break;
            }
            other => bail!("Unknown option: {other}"),
        }
    }
    let app = App {
        socket,
        converter,
        auto_open,
        ..App::workspace(root)?
    };
    if mode == "call" {
        let name = args
            .next()
            .context("Missing tool name")?
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid tool name"))?;
        let input = match args.next() {
            Some(raw) => serde_json::from_str(raw.to_str().context("Expected UTF-8")?)?,
            None => serde_json::from_reader(std::io::Read::take(io::stdin(), LIMIT as u64))?,
        };
        anyhow::ensure!(args.next().is_none(), "Unexpected trailing arguments");
        let value = app.invoke(&name, input)?;
        return cli_output(&serde_json::to_string(&value)?);
    }
    anyhow::ensure!(args.next().is_none(), "Unexpected trailing arguments");
    if mode == "tools" {
        return cli_output(&serde_json::to_string_pretty(&schema::catalog())?);
    }
    let mut reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    let mut session = protocol::Session::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        let size =
            std::io::Read::take(&mut reader, (LIMIT + 1) as u64).read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if size > LIMIT && !line.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
        }
        let reply = if size > LIMIT {
            Some(protocol::failure(Value::Null, -32600, "Message too large"))
        } else {
            session.reply(&app, &line)
        };
        if let Some(message) = reply {
            serde_json::to_writer(&mut writer, &message)?;
            writeln!(writer)?;
            writer.flush()?;
        }
    }
    Ok(())
}

pub fn version() -> Value {
    json!({"name":"blockbench_mcp","version":env!("CARGO_PKG_VERSION")})
}

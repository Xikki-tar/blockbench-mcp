<h1 align="center">Blockbench MCP</h1>

<p align="center">
  A local MCP server for modeling, texturing, and animation in Blockbench
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/quick_start.md">Usage guide</a> ·
  <a href="docs/guide.md#все-инструменты">Tool reference (Russian)</a> ·
  <a href="docs/guide.md" lang="ru">Русская документация</a>
</p>

<p align="center">
  <img src="docs/media/glow.gif" alt="A rotating tesseract with a glowing crystal and orbiting sparks">
</p>

<p align="center">
  <strong>Glowing tesseract</strong><br>
  <a href="docs/quick_start.md#run-the-offline-example">Geometry and rotation</a> ·
  <a href="docs/quick_start.md#add-glow-to-the-model">Glow and GIF capture</a>
</p>

Blockbench MCP lets you control the active scene in Blockbench from an MCP client. You can create and move parts, paint directly on faces, edit keyframes, and record animations.

To create the animation above, two Python scripts turned the frame of the [Copper Orbit model](workspace/copper_orbit/project/model.bbmodel) into a 3D projection of a four-dimensional cube and added glow and sparks. The MCP client then opened the model in Blockbench, loaded the emission map, and recorded the GIF using `render_animation`.

## Features

- **Modeling** — Create cubes and polygon meshes, compare model versions, and check for intersections and gaps.
- **Textures and UVs** — Paint on a texture atlas, detect UV stretching, and trace a point in a rendered image back to its texture pixel.
- **Animation** — Synchronize clips, check for seamless loops, and measure distances between moving parts.
- **Rendering** — Capture PNGs, record GIFs and MP4s, animate the camera, and resume interrupted captures.

You can inspect files and render models without opening Blockbench. These operations are available through MCP, the [Python API](scripts/blockbench.py), and the command line.

## Quick start

### 1. Build the server

Building on Linux requires Rust 1.90 or later. Clone the repository and build the server.

```sh
git clone https://github.com/Xikki-tar/blockbench-mcp.git
cd blockbench-mcp
cargo build --release --locked
install -Dm755 target/release/blockbench_mcp bin/blockbench_mcp
```

### 2. Configure your MCP client

Add a local server in your client's settings. Replace `/path/to/blockbench-mcp` with the absolute path to the repository.

| Setting | Value |
| --- | --- |
| Transport | `stdio` |
| Executable | `/path/to/blockbench-mcp/bin/blockbench_mcp` |
| Arguments | `--workspace` and `/path/to/blockbench-mcp/workspace` |

The client starts the server automatically. Use paths relative to `workspace/` for models and textures in requests. Choose a new file or directory name for each output.

### 3. Connect Blockbench

Working with an open scene requires **Blockbench Desktop 5.1.0** or later.

1. Drag [blockbench_mcp.js](plugin/blockbench_mcp.js) into the editor window.
2. Grant the plugin access to the `bb_mcp` directory and the `net` module.
3. To open the tesseract model in GeckoLib format, enable **GeckoLib Animation Utils**.
4. Call the `status` tool from your MCP client or run the following command from the repository root.

```sh
./bin/blockbench_mcp --workspace workspace call status '{}'
```

A response containing `"connected": true` confirms that the server can communicate with the editor. If the server cannot find a Blockbench window, [check the plugin settings](docs/quick_start.md#connect-the-editor).

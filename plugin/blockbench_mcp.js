(() => {
    const id = "blockbench_mcp"
    const version = "0.12.0"
    const instance = window.crypto.getRandomValues(new Uint32Array(1))[0]
    const revisions = new WeakMap()
    const java_links = new WeakMap()
    const emissions = new WeakMap()
    const source_files = new WeakMap()
    const dirs = ["north", "south", "east", "west", "up", "down"]
    const changes = ["finished_edit", "undo", "redo"]
    const limit = 32 * 1024 * 1024
    let listener
    let endpoint
    let pending = 0
    let queue = Promise.resolve()

    function check(ok, message) {
        if (!ok) throw new Error(message)
    }

    function valid_name(value) {
        check(typeof value === "string" && value.trim() && value.length <= 160 &&
            !/[\\/\x00-\x1f]/.test(value) && !["__proto__", "prototype", "constructor"].includes(value),
            "Invalid name")
        return value
    }

    function vec(value, length = 3) {
        check(Array.isArray(value) && value.length === length && value.every(n =>
            Number.isFinite(n) && Math.abs(n) <= 65536), "Invalid coordinate array")
        return value.slice()
    }

    function bump() {
        if (Project) revisions.set(Project, (revisions.get(Project) || 0) + 1)
    }

    function summary() {
        const info = {instance, plugin: version, blockbench: Blockbench.version, geckolib: !!Formats.geckolib_model}
        if (!Project) return {...info, project: null}
        return {
            ...info, project: Project.uuid, revision: revisions.get(Project) || 0, name: Project.name,
            format: Format.id, resolution: [Project.texture_width, Project.texture_height],
            cubes: Cube.all.length, groups: Group.all.length,
            mode: Modes.selected?.id ?? null,
            timeline: Modes.animate ? {
                animation: Animation.selected?.uuid ?? null, time: Timeline.time, playing: !!Timeline.playing,
                active: Animation.all.filter(clip => clip.playing).map(clip => clip.uuid),
                animator: Timeline.selected_animator?.uuid ?? null, selected_keys: Timeline.selected.length
            } : null,
            textures: Texture.all.map(t => ({id: t.uuid, name: t.name, width: t.width, height: t.height})),
            animations: Animation.all.map(a => ({id: a.uuid, name: a.name, length: a.length})),
            selected: [...Group.all, ...Cube.all].filter(e => e.selected).map(e => e.uuid)
        }
    }

    function guard(p) {
        check(Project && Project.uuid === p.project, "The active project changed. Read scene first.")
        check(p.revision == null || p.revision === (revisions.get(Project) || 0), "Stale revision. Read scene first.")
        check(!Undo.current_save, "An edit is in progress")
    }

    function pose(cube) {
        const mesh = cube.mesh
        mesh.updateWorldMatrix(true, false)
        const box = new THREE.Box3().setFromBufferAttribute(mesh.geometry.getAttribute("position"))
        const center = box.getCenter(new THREE.Vector3()).applyMatrix4(mesh.matrixWorld)
        const size = box.getSize(new THREE.Vector3()).toArray()
        const axes = size.map((d,i) => new THREE.Vector3()
            .setFromMatrixColumn(mesh.matrixWorld, i).multiplyScalar(d).toArray())
        return {center:center.toArray(), axes}
    }

    function scene(p) {
        if (p.project) guard(p)
        const state = summary()
        if (!Project || p.detail === "summary") return state
        const start = p.offset ?? 0
        const nodes = [...Group.all, ...Cube.all]
        state.elements = nodes.slice(start, start + Math.min(p.limit ?? 128, 1024)).map(e => {
            const item = {id: e.uuid, name: e.name, type: e.type, parent: e.parent?.uuid ?? null,
                origin: e.origin, rotation: e.rotation, visible: e.visibility}
            if (e instanceof Cube) {
                Object.assign(item, {from: e.from, to: e.to, box_uv: e.box_uv})
                if (p.pose) item.world = pose(e)
                if (p.detail === "full") {
                    item.faces = {}
                    for (const [side, f] of Object.entries(e.faces)) {
                        item.faces[side] = f.texture === null ? null : {uv: f.uv, rotation: f.rotation, texture: f.texture}
                    }
                }
            }
            return item
        })
        state.total = nodes.length
        return state
    }

    function find_one(list, key) {
        const exact = list.find(e => e.uuid === key)
        if (exact) return exact
        const matches = list.filter(e => e.name === key)
        check(matches.length === 1, matches.length ? "Ambiguous name, use UUID: " + key : "Unknown element: " + key)
        return matches[0]
    }

    function pick_texture(key) {
        if (key) return find_one(Texture.all, key)
        return Texture.selected || Texture.getDefault() || Texture.all[0]
    }

    function png(texture) {
        check(texture && texture.width > 0 && texture.height > 0 && !texture.error, "No readable texture")
        return texture.getDataURL().split(",")[1]
    }

    function bitmap(data) {
        check(typeof data === "string" && data.startsWith("iVBOR"), "A base64 PNG is required")
        const image = new Image()
        image.src = "data:image/png;base64," + data
        return image.decode().then(() => {
            check(image.width <= 2048 && image.height <= 2048, "Maximum PNG size is 2048")
            return image
        })
    }

    function apply_bitmap(tex, image) {
        check(!tex.layers_enabled, "Flatten layers first or edit a copy")
        tex.internal = true
        tex.saved = false
        tex.width = tex.canvas.width = image.width
        tex.height = tex.canvas.height = image.height
        tex.ctx.imageSmoothingEnabled = false
        tex.ctx.drawImage(image, 0, 0)
        tex.updateChangesAfterEdit()
        tex.updateMaterial()
    }

    function attach(image, name) {
        const tex = new Texture({name: valid_name(name || "texture.png"), keep_size: true})
        tex.add(false)
        apply_bitmap(tex, image)
        for (const cube of Cube.all) {
            for (const f of Object.values(cube.faces)) if (f.texture !== null) f.texture = tex.uuid
        }
        tex.select()
        return tex
    }

    function redraw() {
        Canvas.updateAll()
        updateSelection()
    }

    async function put_texture(p) {
        const image = await bitmap(p.data)
        guard(p)
        let tex = pick_texture(p.texture)
        const created = !tex
        if (tex) {
            check(!tex.layers_enabled && tex.internal, "Use a flat, embedded texture to protect linked files")
            check(tex.width === image.width && tex.height === image.height, "Replacing a texture must keep its pixel dimensions")
        }
        const changes = {textures: tex ? [tex] : [], bitmap: true, elements: created ? Cube.all : []}
        Undo.initEdit(changes)
        try {
            if (created) {
                tex = attach(image, p.name)
                changes.textures = [tex]
            } else {
                apply_bitmap(tex, image)
            }
            redraw()
            Undo.finishEdit("MCP: paint texture", changes)
        } catch (error) {
            Undo.cancelEdit(true)
            throw error
        }
        return {...summary(), texture: tex.uuid}
    }

    function face_rect(face, tex) {
        const sx = tex.width / Project.getUVWidth(tex)
        const sy = tex.height / Project.getUVHeight(tex)
        const [u, v, s, t] = face.uv.map((n, i) => n * (i % 2 ? sy : sx))
        const x = Math.floor(Math.min(u, s) + 1e-7)
        const y = Math.floor(Math.min(v, t) + 1e-7)
        const end_x = Math.ceil(Math.max(u, s) - 1e-7)
        const end_y = Math.ceil(Math.max(v, t) - 1e-7)
        return {x, y, end_x, end_y, flip_x: s < u, flip_y: t < v, rotation: face.rotation || 0}
    }

    function read_texture(p) {
        guard(p)
        if (!p.face) {
            const tex = pick_texture(p.texture)
            return {...summary(), data: png(tex), texture: tex.uuid}
        }
        check(!p.texture, "A face already specifies its texture")
        const cube = find_one(Cube.all, p.face.cube)
        const side = p.face.side
        check(dirs.includes(side), "Unknown cube side")
        const face = cube.faces[side]
        const tex = face.getTexture()
        check(tex && face.texture !== null, "Face has no texture")
        check(!tex.frameCount || tex.frameCount === 1, "Use atlas coordinates on animated textures")
        const rect = face_rect(face, tex)
        let shared = 0
        for (const other of Cube.all) {
            for (const candidate of Object.values(other.faces)) {
                if (candidate === face || candidate.texture === null || candidate.getTexture() !== tex) continue
                const r = face_rect(candidate, tex)
                if (r.x < rect.end_x && r.end_x > rect.x && r.y < rect.end_y && r.end_y > rect.y) shared++
            }
        }
        return {...summary(), data: png(tex), texture: tex.uuid, face: {...rect, shared, cube:cube.uuid, side}}
    }

    function animation_codec() {
        const codec = Format.animation_codec || Codecs.bedrock.format.animation_codec
        check(codec && Format.animation_mode, "This project does not support skeletal animation")
        return codec
    }

    function load_clips(input) {
        check(input.animations && typeof input.animations === "object", "Expected an animations object")
        for (const [name, clip] of Object.entries(input.animations)) {
            valid_name(name)
            check(clip && clip.bones && typeof clip.bones === "object", "Expected bones for " + name)
            for (const key of Object.keys(clip.bones)) find_one(Group.all, key)
        }
        const loaded = animation_codec().loadFile({json: input, content: JSON.stringify(input), path: ""})
        check(loaded?.length === Object.keys(input.animations).length, "Animation import incomplete")
    }

    function safe_model(model) {
        const walk = [[model, 0]]
        let count = 0
        while (walk.length) {
            const [obj, depth] = walk.pop()
            check(++count <= 200000 && depth < 96, "Model nesting or object count limit")
            for (const [key, value] of Object.entries(obj)) {
                check(!["__proto__", "prototype", "constructor"].includes(key), "Reserved property")
                if (key === "path" || key.endsWith("_path") || key === "history" || key === "reference_images") {
                    delete obj[key]
                } else if (value && typeof value === "object") {
                    walk.push([value, depth + 1])
                }
            }
        }
        for (const t of Array.isArray(model.textures) ? model.textures : []) {
            check(typeof t.source === "string" && t.source.startsWith("data:image/png;base64,"), "BBModel requires embedded PNGs")
        }
    }

    async function open_tab(p) {
        if (p.auto_open) {
            check(!capture && !Dialog.open && (!Project || !Undo.current_save), "Finish the current edit, dialog or capture first")
            if (p.file_id) {
                const existing = ModelProject.all.find(tab =>
                    source_files.get(tab) === p.file_id || tab.save_path === p.file_id || tab.export_path === p.file_id)
                if (existing) {
                    if (Project !== existing) existing.select()
                    check(Project === existing, "Could not select the existing project")
                    return {...summary(), emission: emissions.has(existing), reused: true}
                }
            }
        }
        const model = p.model
        if (model) safe_model(model)
        const kind = p.format || "geckolib"
        const formats = {java: "java_block", geckolib: Formats.geckolib_model ? "geckolib_model" : "bedrock", bedrock: "bedrock", free: "free"}
        const key = kind === "bbmodel" ? model?.meta?.model_format : formats[kind]
        check(["free", "bedrock", "java_block", "geckolib_model"].includes(key) && Formats[key], "Unsupported or unavailable format")
        const geometry = model?.["minecraft:geometry"]
        if (model && ["bedrock", "geckolib"].includes(kind)) {
            check(geometry?.length === 1 && Array.isArray(geometry[0].bones), "Expected one GeckoLib geometry")
        }
        const image = p.data ? await bitmap(p.data) : null
        const glow = p.emission_data ? await bitmap(p.emission_data) : null
        if (glow) check(image && glow.width === image.width && glow.height === image.height, "Emission and texture sizes differ")
        const title = valid_name(p.name || model?.name || "mcp_model")
        const w = p.width ?? geometry?.[0]?.description?.texture_width ?? model?.texture_size?.[0] ?? image?.width ?? 16
        const h = p.height ?? geometry?.[0]?.description?.texture_height ?? model?.texture_size?.[1] ?? image?.height ?? 16
        check([w,h].every(n => Number.isInteger(n) && n > 0 && n <= 2048), "Invalid resolution")
        check(!Project || !Undo.current_save, "Finish the current edit first")
        if (p.auto_open) check(!capture && !Dialog.open, "Finish the current dialog or capture first")
        const previous = Project
        check(setupProject(Formats[key]), "Cannot create project")
        const project = Project
        try {
            project.name = title
            project.model_identifier = title
            project.texture_width = w
            project.texture_height = h
            project.box_uv = false
            if (kind === "bbmodel") {
                Codecs.project.parse(model, "")
                if (p.name) project.name = title
            } else if (model && kind === "java") {
                const links = model.textures || {}
                const used = new Set()
                for (const element of model.elements) {
                    for (const face of Object.values(element.faces || {})) {
                        if (face.texture) used.add(face.texture)
                        face.texture = "#missing"
                    }
                }
                check(used.size <= 1, "Use a single atlas for Java import")
                java_links.set(project, {links, key: [...used][0] || "#0"})
                model.textures = {}
                Codecs.java_block.parse(model, "")
            } else if (geometry) {
                Codecs.bedrock.parseGeometry({object: geometry[0]}, {switch_to_existing_tab: false})
            }
            if (p.data) {
                check(!Texture.all.length, "Project already has textures")
                attach(image, "texture.png")
                if (glow) emissions.set(project, glow)
            } else if (kind !== "bbmodel" && !Texture.all.length) {
                const canvas = document.createElement("canvas")
                canvas.width = w
                canvas.height = h
                const ctx = canvas.getContext("2d")
                const color = (p.background || "b49cd6").replace(/^#/, "")
                check(/^[0-9a-f]{6}([0-9a-f]{2})?$/i.test(color), "Expected hex background")
                ctx.fillStyle = "#" + color
                ctx.fillRect(0, 0, w, h)
                attach(canvas, "texture.png")
            }
            if (p.clips) {
                safe_model(p.clips)
                load_clips(p.clips)
            }
            if (p.file_id) source_files.set(project, p.file_id)
            if (p.auto_open && p.name) project.name = title
            project.saved = false
            redraw()
            if (Cube.all.length) Preview.selected.controls?.update()
            return {...summary(), emission: !!glow, ...(p.auto_open ? {reused: false} : {})}
        } catch (error) {
            if (Project === project) await project.close(true)
            if (previous && ModelProject.all.includes(previous)) previous.select()
            throw error
        }
    }

    function set_faces(cube, map) {
        check(cube instanceof Cube && map && typeof map === "object", "Expected cube faces")
        cube.box_uv = false
        cube.autouv = 0
        for (const side of Object.keys(map)) check(side === "all" || dirs.includes(side), "Unknown cube face " + side)
        for (const side of dirs) {
            const spec = Object.hasOwn(map, side) ? map[side] : map.all
            if (spec === undefined) continue
            const face = cube.faces[side]
            if (spec === null) {
                face.texture = null
                continue
            }
            const rotation = spec.rotation ?? 0
            check([0,90,180,270].includes(rotation), "Expected a quarter turn")
            const uv = vec(Array.isArray(spec) ? spec : spec.uv, 4)
            check(uv.every((v, i) => v >= 0 && v <= (i % 2 ? Project.texture_height : Project.texture_width)), "UV is outside the atlas")
            const selected = pick_texture(spec.texture)
            face.extend({uv, rotation, texture: selected?.uuid || false})
        }
    }

    function set_parent(node, parent) {
        const dest = parent == null || parent === "root" ? "root" : find_one(Group.all, parent)
        for (let ancestor = dest; ancestor && ancestor !== "root"; ancestor = ancestor.parent) {
            check(ancestor !== node, "Cannot create a parent cycle")
        }
        node.addTo(dest)
    }

    function apply_edit(op) {
        if (op.op === "animation") {
            safe_model(op.clip)
            const name = valid_name(op.name)
            const before = Animation.all.find(a => a.name === name)
            if (before) before.remove(false, false)
            load_clips({format_version: "1.8.0", animations: {[name]: op.clip}})
            return
        }
        if (["cube", "group"].includes(op.op)) {
            const name = valid_name(op.name)
            check(![...Group.all, ...Cube.all].some(n => n.name === name), "Name is already in use: " + name)
            const attrs = {name, origin: vec(op.origin ?? [0,0,0]), rotation: vec(op.rotation ?? [0,0,0])}
            if (op.op === "group") {
                const group = new Group(attrs)
                set_parent(group, op.parent)
                group.init()
            } else {
                const from = vec(op.from), to = vec(op.to)
                check(to.every((n,i) => n >= from[i]), "Cube to must not precede from")
                const cube = new Cube({...attrs, from, to, box_uv: false, autouv: 0})
                set_faces(cube, {all: [0,0,Project.texture_width,Project.texture_height], ...op.faces})
                set_parent(cube, op.parent)
                cube.init()
            }
            return
        }
        const node = find_one([...Cube.all, ...Group.all], op.target)
        if (op.op === "remove") {
            check(!(node instanceof Group) || node.children.length === 0, "Remove children explicitly before deleting a group")
            node.remove(false)
        } else if (op.op === "uv") {
            set_faces(node, op.faces)
        } else if (op.op === "update") {
            if (op.name !== undefined) node.name = valid_name(op.name)
            if (op.origin) node.origin.splice(0, 3, ...vec(op.origin))
            if (op.rotation) node.rotation.splice(0, 3, ...vec(op.rotation))
            if (op.visible !== undefined) node.visibility = !!op.visible
            if (op.from || op.to) {
                check(node instanceof Cube, "Only cubes have bounds")
                const from = vec(op.from || node.from), to = vec(op.to || node.to)
                check(to.every((n,i) => n >= from[i]), "Inverted cube")
                node.from.splice(0, 3, ...from)
                node.to.splice(0, 3, ...to)
            }
            if (Object.hasOwn(op, "parent")) set_parent(node, op.parent)
            if (op.faces) set_faces(node, op.faces)
        } else {
            throw new Error("Unknown edit " + op.op)
        }
    }

    function edit(p) {
        guard(p)
        check(Array.isArray(p.operations) && p.operations.length > 0 && p.operations.length <= 2048, "Invalid batch length")
        check(Outliner.elements.every(e => e instanceof Cube), "This batch editor supports cuboid projects")
        const animation = p.operations.some(op => op.op === "animation")
        const aspects = {outliner: true, elements: [...Cube.all], groups: [...Group.all]}
        if (animation) aspects.animations = [...Animation.all]
        Undo.initEdit(aspects)
        try {
            try {
                for (const op of p.operations) apply_edit(op)
                redraw()
            } finally {
                aspects.elements = [...Cube.all]
                aspects.groups = [...Group.all]
                if (animation) aspects.animations = [...Animation.all]
            }
            Undo.finishEdit(p.label || "MCP: batch", aspects)
        } catch (error) {
            Undo.cancelEdit(true)
            redraw()
            throw error
        }
        return summary()
    }

    function history(p) {
        guard(p)
        check(p.direction === "undo" ? Undo.index > 0 : Undo.index < Undo.history.length, "History boundary")
        if (p.direction === "undo") Undo.undo()
        else Undo.redo()
        return summary()
    }

    function clip_set(clip, overlays = []) {
        check(Array.isArray(overlays) && overlays.length <= 8, "Use up to eight additional clips")
        const clips = new Set([clip])
        for (const key of overlays) {
            check(typeof key === "string" && key.length, "Expected clip name or UUID")
            const layer = find_one(Animation.all, key)
            check(!clips.has(layer), "Repeated animation")
            check(layer.length > 0, "Empty overlay")
            clips.add(layer)
        }
        return clips
    }

    function playback(p) {
        guard(p)
        check(Format.animation_mode, "This format has no animation mode")
        if (p.mode === "stop") {
            Timeline.pause()
            Modes.options.edit.select()
            return summary()
        }
        const clip = p.animation ? find_one(Animation.all, p.animation) : Animation.selected || Animation.all[0]
        check(clip, "Animation not found")
        const clips = p.animation || p.overlays ? clip_set(clip, p.overlays) : null
        if (p.time != null) check(p.time >= 0 && p.time <= clip.length && p.time <= 1000, "Time outside clip or timeline")
        Modes.options.animate.select()
        clip.select()
        if (clips) for (const other of Animation.all) other.playing = clips.has(other)
        Timeline.pause()
        if (p.time != null || p.mode === "seek") Timeline.setTime(p.time || 0)
        Animator.preview()
        if (p.mode === "play") Timeline.start()
        return {...summary(), animation: clip.name, time: Timeline.time, playing: Timeline.playing}
    }

    function export_model(p) {
        guard(p)
        const tex = pick_texture(p.texture)
        const result = {...summary(), data: tex ? png(tex) : null}
        if (p.format === "bbmodel") {
            result.model = JSON.parse(JSON.stringify(Codecs.project.compile({raw:true, bitmaps:true, absolute_paths:false})))
            safe_model(result.model)
            return result
        }
        check(Outliner.elements.every(e => e instanceof Cube), "Native export supports only cubes")
        check(Cube.all.length > 0, "Add at least one cube before exporting")
        if (Format.id === "java_block") {
            check(Texture.all.length <= 1, "Use BBModel for Java models with multiple textures")
            const previous = java_links.get(Project)
            const model = Codecs.java_block.compile({raw: true, prevent_dialog: true, cube_name: true})
            const texture = previous?.key || "#0"
            model.textures = {...previous?.links}
            if (!model.textures[texture.slice(1)]) model.textures[texture.slice(1)] = "block/texture"
            for (const element of model.elements || []) {
                for (const face of Object.values(element.faces || {})) face.texture = texture
            }
            result.model = model
        } else {
            check(["geckolib_model","bedrock"].includes(Format.id), "Use BBModel for free format")
            result.model = Codecs.bedrock.compile({raw: true})
            if (Animation.all.length) {
                const codec = animation_codec()
                const clips = {}
                for (const anim of Animation.all) clips[valid_name(anim.name)] = codec.compileAnimation(anim)
                result.animations = {format_version:"1.8.0", animations: clips}
            }
        }
        return result
    }

    function render_emission(view, camera, image) {
        const renderer = view.renderer
        const clear = renderer.autoClear
        const color = renderer.getClearColor(new THREE.Color()).clone()
        const alpha = renderer.getClearAlpha()
        const map = new THREE.Texture(image)
        map.magFilter = map.minFilter = THREE.NearestFilter
        map.generateMipmaps = false
        map.needsUpdate = true
        const material = new THREE.MeshBasicMaterial({
            map, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false
        })
        const base = Texture.all.length === 1 && Texture.all[0].canvas
        const mask = base && new THREE.CanvasTexture(base)
        const depth = mask && new THREE.MeshBasicMaterial({
            map: mask, alphaTest: 0.999, colorWrite: false, side: THREE.DoubleSide
        })
        try {
            const lights = new THREE.Scene()
            for (const cube of Cube.all) {
                if (!cube.visibility || !cube.mesh?.visible) continue
                const mesh = new THREE.Mesh(cube.mesh.geometry, material)
                mesh.matrixAutoUpdate = false
                mesh.matrix.copy(cube.mesh.matrixWorld)
                lights.add(mesh)
            }
            renderer.autoClear = false
            renderer.setClearColor(0, 1)
            renderer.clear(true, !!depth, false)
            if (depth) {
                mask.magFilter = mask.minFilter = THREE.NearestFilter
                mask.generateMipmaps = false
                lights.overrideMaterial = depth
                renderer.render(lights, camera)
                lights.overrideMaterial = null
            }
            renderer.render(lights, camera)
            return view.canvas.toDataURL("image/png").split(",")[1]
        } finally {
            renderer.autoClear = clear
            renderer.setClearColor(color, alpha)
            if (depth) {
                depth.dispose()
                mask.dispose()
            }
            material.dispose()
            map.dispose()
        }
    }

    function render(p) {
        guard(p)
        const size = p.size ?? 512
        const yaw = (p.yaw ?? 26) * Math.PI / 180
        const pitch = (p.pitch ?? 20) * Math.PI / 180
        const zoom = p.zoom ?? 1
        check(Number.isInteger(size) && size >= 64 && size <= 1536 && zoom >= 0.1 && zoom <= 8 &&
            Math.abs(pitch) <= Math.PI / 2 && Number.isFinite(yaw), "Invalid camera settings")
        const view = Screencam.NoAAPreview
        const box = new THREE.Box3()
        const angle = new THREE.Vector3(Math.sin(yaw) * Math.cos(pitch), Math.sin(pitch), Math.cos(yaw) * Math.cos(pitch))
        const distance = p.distance
        if (distance != null) check(distance >= 0.01 && distance <= 65536, "Invalid perspective distance")
        const camera = distance == null ? view.camOrtho : new THREE.PerspectiveCamera(45, 1, 0.001, distance * 10 + 4096)
        view.setProjectionMode(true)
        view.resize(size, size)
        camera.position.copy(angle).multiplyScalar(128)
        camera.up.set(0, 1, 0)
        if (Math.abs(angle.y) > 0.99999) camera.up.set(0, 0, -Math.sign(angle.y))
        camera.lookAt(0,0,0)
        const inverse = camera.quaternion.clone().invert()
        for (const cube of Cube.all) {
            if (!cube.visibility || !cube.mesh?.visible) continue
            const mesh = cube.mesh
            mesh.updateWorldMatrix(true, false)
            const pos = mesh.geometry.getAttribute("position")
            for (let i=0; i<pos.count; i++) {
                const pt = new THREE.Vector3().fromBufferAttribute(pos,i).applyMatrix4(mesh.matrixWorld).applyQuaternion(inverse)
                box.expandByPoint(pt)
            }
        }
        check(!box.isEmpty(), "No visible cube to render")
        const center = p.center ? new THREE.Vector3(...vec(p.center)) : box.getCenter(new THREE.Vector3()).applyQuaternion(camera.quaternion)
        const extent = box.getSize(new THREE.Vector3())
        const span = p.span ?? Math.max(extent.x, extent.y, 0.01) * 1.16 / zoom
        check(Number.isFinite(span) && span >= 0.001 && span <= 131072, "Invalid view span")
        view.controls.target.copy(center)
        const reach = distance ?? Math.max(128, extent.z * 2)
        camera.position.copy(center).addScaledVector(angle, reach)
        camera.lookAt(center)
        if (distance != null) {
            camera.fov = 2 * Math.atan(span / (2 * reach)) * 180 / Math.PI
            const eye = camera.position.dot(angle)
            camera.near = Math.max(0.001, Math.min(reach * 0.25, (eye - box.max.z) * 0.5))
            camera.far = Math.max(reach, eye - box.min.z) * 1.1 + 1
        } else {
            camera.zoom = (camera.right - camera.left) / span
        }
        camera.updateProjectionMatrix()
        const result = {project: Project.uuid, size, center:center.toArray(), span}
        Canvas.withoutGizmos(() => {
            view.renderer.render(scene_root(), camera)
            result.data = view.canvas.toDataURL("image/png").split(",")[1]
            const glow = emissions.get(Project)
            if (glow) result.light_data = render_emission(view, camera, glow)
        })
        return result
    }

    function scene_root() {
        let root = Cube.all[0].mesh
        while (root.parent) root = root.parent
        return root
    }

    let capture

    function same_selection(current, previous) {
        return current.length === previous.length && previous.every((item, index) => current[index] === item)
    }

    function restore_selection(state) {
        if (!same_selection(Outliner.selected, state.elements) || !same_selection(Group.multi_selected, state.groups)) {
            unselectAllElements()
            for (const group of state.groups) {
                if (!Group.all.includes(group)) continue
                Group.multi_selected.safePush(group)
                group.selected = true
            }
            for (const element of state.elements) {
                if (!Outliner.elements.includes(element)) continue
                Outliner.selected.safePush(element)
                element.selected = true
            }
        }
        if (Project.mesh_selection) Object.assign(Project.mesh_selection, state.mesh_selection)
        if (Project.spline_selection) Object.assign(Project.spline_selection, state.spline_selection)
        updateSelection()
        if (!state.clip || Animation.selected !== state.clip) return
        const available = new Set(Object.values(state.clip.animators))
        if (!same_selection(Timeline.animators, state.tracks)) {
            Timeline.animators.splice(0)
            for (const track of state.tracks) if (available.has(track)) Timeline.animators.push(track)
        }
        if (Timeline.selected_animator) Timeline.selected_animator.selected = false
        Timeline.selected_animator = available.has(state.animator) ? state.animator : null
        if (Timeline.selected_animator) Timeline.selected_animator.selected = true
        if (!same_selection(Timeline.selected, state.keys) || state.keys.some(key => !key.selected)) {
            for (const key of Timeline.selected) key.selected = false
            Timeline.selected.splice(0)
            const keys = new Set(Timeline.keyframes)
            for (const key of state.keys) {
                if (!keys.has(key)) continue
                Timeline.selected.push(key)
                key.selected = true
            }
            updateKeyframeSelection()
        }
    }

    function restore_capture() {
        const state = capture
        if (!state) return
        capture = null
        clearTimeout(state.timer)
        if (Project !== state.project) return
        Timeline.pause()
        if (state.clip && Animation.all.includes(state.clip)) state.clip.select()
        for (const [clip, playing] of state.active) if (Animation.all.includes(clip)) clip.playing = playing
        Timeline.setTime(state.time)
        if (Modes.selected !== state.mode) state.mode.select()
        restore_selection(state)
        if (Modes.animate) {
            Animator.preview()
            if (state.playing) Timeline.start()
        }
    }

    function begin_capture(p) {
        guard(p)
        check(!capture, "Another animation is being rendered")
        check(Format.animation_mode, "This format has no animation mode")
        const clip = find_one(Animation.all, p.animation)
        check(clip.length > 0, "Empty animation")
        const clips = clip_set(clip, p.overlays)
        let probe
        if (p.probe !== undefined) {
            check(Array.isArray(p.probe) && p.probe.length && p.probe.length <= 256, "Expected 1..256 probe targets")
            const nodes = [...Group.all, ...Cube.all]
            probe = p.probe.map(key => find_one(nodes, key))
            check(probe.every(node => node.mesh), "Probe target has no world transform")
        }
        capture = {
            project:Project, token:window.crypto.randomUUID(), mode:Modes.selected, clip:Animation.selected,
            time:Timeline.time, playing:Timeline.playing, active:Animation.all.map(c => [c,c.playing]),
            tracks:[...Timeline.animators], animator:Timeline.selected_animator, keys:[...Timeline.selected],
            mesh_selection:JSON.parse(JSON.stringify(Project.mesh_selection || {})),
            spline_selection:JSON.parse(JSON.stringify(Project.spline_selection || {})),
            elements:[...Outliner.selected], groups:[...Group.multi_selected], target:clip, clips, probe
        }
        try {
            if (!Modes.animate) Modes.options.animate.select()
            Timeline.pause()
            clip.select()
            for (const other of Animation.all) other.playing = clips.has(other)
            capture.timer = setTimeout(restore_capture, 30000)
            return {token:capture.token, length:clip.length, revision:revisions.get(Project) || 0,
                probe:probe?.map(node => ({id:node.uuid, name:node.name, type:node.type}))}
        } catch (error) {
            restore_capture()
            throw error
        }
    }

    function capture_frame(p) {
        guard(p)
        check(capture && capture.project === Project && p.token === capture.token, "Capture is no longer active")
        check(Modes.animate && Animation.selected === capture.target && !Timeline.playing, "Timeline changed during capture")
        check(Animation.all.every(c => !!c.playing === capture.clips.has(c)), "Active clips changed during capture")
        check(p.time >= 0 && p.time <= capture.target.length + 1e-6, "Time outside clip")
        clearTimeout(capture.timer)
        capture.timer = setTimeout(restore_capture, 30000)
        Timeline.setTime(p.time)
        check(Math.abs(Timeline.time - p.time) < 1e-6, "Time outside editor timeline")
        Animator.preview()
        if (capture.probe) {
            return {poses:capture.probe.map(node => node instanceof Cube
                ? pose(node)
                : {center:node.mesh.getWorldPosition(new THREE.Vector3()).toArray()})}
        }
        return render(p)
    }

    function installed_plugins() {
        const plugins = Plugins.all.filter(item => item.installed).map(item => ({
            id: item.id, title: item.title || item.id, version: item.version || null,
            author: item.author || "", description: item.description || "", tags: item.tags || [],
            source: item.source, enabled: !item.disabled, variant: item.variant || "both",
            min_version: item.min_version || null, max_version: item.max_version || null
        }))
        return {instance, blockbench: Blockbench.version, plugins}
    }

    async function dispatch(request) {
        check(request?.protocol === 1 && request.params && typeof request.params === "object", "Invalid request")
        const p = request.params
        switch (request.action) {
            case "status": return summary()
            case "plugin_list": return installed_plugins()
            case "project_open": return open_tab(p)
            case "scene": return scene(p)
            case "edit": return edit(p)
            case "history": return history(p)
            case "playback": return playback(p)
            case "render": return render(p)
            case "begin_capture": return begin_capture(p)
            case "capture_frame": return capture_frame(p)
            case "end_capture":
                check(capture && p.token === capture.token, "Unknown capture")
                restore_capture()
                return summary()
            case "export": return export_model(p)
            case "read_texture": return read_texture(p)
            case "put_texture": return put_texture(p)
            default: throw new Error("Unsupported operation")
        }
    }

    function connect(socket) {
        socket.on("error", () => socket.destroy())
        socket.setTimeout(25000, () => socket.destroy())
        socket.setEncoding("utf8")
        let input = ""
        let submitted = false
        socket.on("data", chunk => {
            if (submitted) return
            input += chunk
            if (input.length > limit || pending >= 16) return socket.destroy()
            const end = input.indexOf("\n")
            if (end < 0) return
            submitted = true
            pending++
            queue = queue.then(async () => {
                try {
                    if (socket.destroyed) return
                    const request = JSON.parse(input.slice(0, end))
                    const result = await dispatch(request)
                    const response = JSON.stringify({protocol:1, ok:true, result})
                    check(response.length < limit, "Response too large")
                    socket.end(response + "\n")
                } catch (error) {
                    console.error("[Blockbench MCP]", error?.stack || error)
                    socket.end(JSON.stringify({protocol:1, ok:false, error:String(error?.message ?? error)}) + "\n")
                } finally {
                    pending--
                }
            })
        })
    }

    function disconnect() {
        if (listener?.listening) listener.close()
        listener = null
    }

    function start() {
        try {
            const path = require("path")
            const folder = path.resolve(Plugins.path, "..", "bb_mcp")
            const fs = require("fs", {scope: folder, message:"Для локального сокета в каталоге профиля Blockbench."})
            const net = require("net", {message:"Для локальной связи с Rust через Unix-сокет. TCP-порт не открывается."})
            check(fs && net, "Access denied")
            fs.mkdirSync(folder, {recursive:true, mode:0o700})
            check((fs.statSync(folder).mode & 0o077) === 0, "Socket directory must be private")
            endpoint = path.join(folder, instance + ".sock")
            check(new TextEncoder().encode(endpoint).length < 108, "Socket path too long")
            listener = net.createServer(connect)
            listener.on("error", err => {
                Blockbench.showQuickMessage("MCP: " + err.message, 5000)
                disconnect()
            })
            listener.listen(endpoint, () => {
                Blockbench.showQuickMessage("Blockbench MCP · " + instance, 2500)
                console.log("Blockbench MCP ready", endpoint)
            })
        } catch (error) {
            console.error("Blockbench MCP", error)
            Blockbench.showQuickMessage("MCP: " + String(error), 5000)
        }
    }

    let toggle
    Plugin.register(id, {
        title:"Blockbench MCP",
        author:"Revival Island",
        icon:"view_in_ar",
        description:"Локальное подключение к Rust-серверу для моделей, анимаций, UV и пиксельных текстур.",
        version, min_version:"5.1.0", variant:"desktop",
        onload() {
            for (const name of changes) Blockbench.on(name, bump)
            toggle = new Action("blockbench_mcp_toggle", {
                name:"Blockbench MCP · Подключить / отключить", icon:"cable",
                click() {
                    if (listener) {
                        disconnect()
                        Blockbench.showQuickMessage("Blockbench MCP отключён", 2000)
                    } else start()
                }
            })
            MenuBar.addAction(toggle, "tools")
            start()
        },
        onunload() {
            restore_capture()
            disconnect()
            for (const name of changes) Blockbench.removeListener(name, bump)
            toggle?.delete()
        }
    })
})()

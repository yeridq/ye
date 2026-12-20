import json
import math
import runpy
import sys
from pathlib import Path

import bpy
from mathutils import Vector

lines = []


def load(path):
    if path.suffix.lower() == ".blend":
        bpy.ops.wm.open_mainfile(filepath=str(path), load_ui=False, use_scripts=False)
    else:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        if "FINISHED" not in bpy.ops.import_scene.gltf(filepath=str(path)):
            raise ValueError(f"Cannot import {path.name}")


def geometry(label, strict):
    bpy.context.view_layer.update()
    graph = bpy.context.evaluated_depsgraph_get()
    objects = [o.evaluated_get(graph) for o in bpy.context.scene.objects if o.type == "MESH" and not o.hide_render]
    corners = [o.matrix_world @ Vector(p) for o in objects for p in o.bound_box]
    triangles = sum(len(o.data.loop_triangles) for o in objects)
    if not corners or not triangles or not all(math.isfinite(x) for p in corners for x in p):
        raise ValueError(f"{label}: no renderable triangles or invalid coordinates")
    low = Vector(min(p[i] for p in corners) for i in range(3))
    high = Vector(max(p[i] for p in corners) for i in range(3))
    span = high - low
    missing = [i.name for i in bpy.data.images if i.users and i.source == "FILE" and not i.packed_file
               and not Path(bpy.path.abspath(i.filepath, library=i.library)).is_file()]
    sizes = " x ".join(f"{x:.5g}" for x in span)
    lines.append(f"{label}: {len(objects)} meshes, {triangles} triangles, bounds {sizes}, {len(missing)} missing textures")
    issues = []
    if min(span) <= 0:
        issues.append("zero depth on at least one axis")
    if missing:
        issues.append("missing textures: " + ", ".join(missing[:5]))
    if issues and strict:
        raise ValueError(f"{label}: " + ", ".join(issues))
    lines.extend(issues)
    return corners, (low + high) / 2, span.length


def point(obj, target):
    obj.rotation_euler = (target - obj.location).to_track_quat("-Z", "Y").to_euler()


def setup(bounds, studio, view, inspect=False):
    corners, center, size = bounds
    scene = bpy.context.scene
    scene.render.resolution_x = view["width"]
    scene.render.resolution_y = view["height"]
    scene.render.resolution_percentage = 100
    scene.render.threads_mode = "FIXED"
    scene.render.threads = view["threads"]
    if studio or scene.camera is None:
        bpy.ops.object.camera_add(location=center + Vector((1.15, -1.85, 1.02)) * size)
        camera = scene.camera = bpy.context.object
        point(camera, center)
        camera.data.type = "ORTHO"
        camera.data.clip_start = max(0.00001, size * 0.001)
        camera.data.clip_end = size * 12
        camera.data.sensor_fit = "HORIZONTAL"
        rotation = camera.rotation_euler.to_matrix().transposed()
        offsets = [rotation @ (p - center) for p in corners]
        aspect = view["width"] / view["height"]
        camera.data.ortho_scale = 2.25 * max(max(abs(p.x), abs(p.y) * aspect) for p in offsets)
    if studio or not any(o.type == "LIGHT" for o in scene.objects):
        for direction, energy in [((-0.8, -1.3, 1.6), 68), ((1.2, -0.4, 0.5), 24), ((0, 1, 1.1), 54)]:
            bpy.ops.object.light_add(type="AREA", location=center + Vector(direction) * size)
            light = bpy.context.object
            light.data.energy = energy * size * size
            light.data.shape = "DISK"
            light.data.size = size
            point(light, center)
        scene.world = scene.world or bpy.data.worlds.new("Studio")
        scene.world.color = (0.07, 0.09, 0.12)
    if studio or inspect:
        scene.render.engine = "CYCLES"
        scene.cycles.device = "CPU"
        scene.cycles.samples = 8
        scene.cycles.use_denoising = True
    bpy.context.view_layer.update()


def write_render(path):
    path.parent.mkdir(exist_ok=True, parents=True)
    scene = bpy.context.scene
    scene.render.filepath = str(path)
    scene.render.image_settings.file_format = "PNG"
    scene.render.use_file_extension = False
    if "FINISHED" not in bpy.ops.render.render(write_still=True) or not path.is_file():
        raise ValueError("Render failed")
    lines.append(f"{path.name}: {scene.render.resolution_x}x{scene.render.resolution_y}")


def publish(name, render="preview.png", width=1440, height=960, studio=True, threads=3,
            out=".", glb=True, validate=True):
    lines.clear()
    out = Path(out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    blend, export = out / (name + ".blend"), out / (name + ".glb")
    bounds = geometry("source", validate)
    if studio or render:
        setup(bounds, studio, dict(width=width, height=height, threads=threads))
    if render:
        write_render(out / render)
    prefs = bpy.context.preferences.filepaths
    previous = prefs.save_version, prefs.file_preview_type
    try:
        prefs.save_version = 0
        prefs.file_preview_type = "NONE"
        if "FINISHED" not in bpy.ops.wm.save_as_mainfile(filepath=str(blend)):
            raise ValueError("Blend save failed")
    finally:
        prefs.save_version, prefs.file_preview_type = previous
    outputs = [blend]
    if glb:
        result = bpy.ops.export_scene.gltf(filepath=str(export), export_format="GLB", export_apply=True,
                                           export_cameras=False, export_lights=False, use_renderable=True)
        if "FINISHED" not in result:
            raise ValueError("GLB export failed")
        outputs.append(export)
    for path in outputs:
        if not path.stat().st_size:
            raise ValueError(f"Empty output: {path.name}")
        if validate:
            load(path)
            geometry(path.name, True)
        else:
            lines.append(f"{path.name}: {path.stat().st_size} bytes")

    if render:
        lines.append(f"Preview {out / render}")
    print(" | ".join(lines))


if __name__ == "__main__":
    config, summary = map(Path, sys.argv[-2:])
    options = json.loads(config.read_text("utf-8"))
    view = options["view"]
    if "target" in options:
        source = Path(options["target"]).resolve()
        load(source)
        bounds = geometry(source.name, True)
        if options["screenshot"]:
            setup(bounds, False, view, inspect=True)
            write_render(Path(options["screenshot"]).resolve())
        print("\n".join(lines))
    else:
        script = Path(options["script"]).resolve()
        bpy.ops.wm.read_factory_settings(use_empty=True)
        sys.path.insert(0, str(script.parent))
        sys.argv = [str(script)]
        runpy.run_path(str(script), run_name="__main__")
        publish(options["name"] or script.stem, options["render"], view["width"], view["height"],
                options["studio"], view["threads"], options["out"], options["glb"], options["validate"])
    summary.write_text("\n".join(lines), encoding="utf-8")

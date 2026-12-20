from pathlib import Path
import bmesh
import bpy
import numpy as np
import ye_scene


def contours(mask):
    v = np.pad(np.asarray(mask, dtype=np.uint8), 1)
    tiles = v[:-1, :-1] + 2*v[:-1, 1:] + 4*v[1:, 1:] + 8*v[1:, :-1]
    segments = [(), (0,3), (1,0), (1,3), (2,1), (0,3,2,1), (2,0), (2,3),
                (3,2), (0,2), (1,0,3,2), (1,2), (3,1), (0,1), (3,0), ()]
    edges = {}
    for y, x in np.argwhere((tiles > 0) & (tiles < 15)).tolist():
        i, j = x*2, y*2
        points = ((i,j-1),(i+1,j),(i,j+1),(i-1,j))
        ids = iter(segments[tiles[y,x]])
        for a, b in zip(ids, ids):
            edges[points[a]] = points[b]
    while edges:
        start, p = edges.popitem()
        loop = [start]
        while p != start:
            loop.append(p)
            p = edges.pop(p)
        turns = []
        for prev, point, nxt in zip(loop[-1:] + loop, loop, loop[1:] + [loop[0]]):
            if (point[0]-prev[0])*(nxt[1]-point[1]) != (point[1]-prev[1])*(nxt[0]-point[0]):
                turns.append(point)
        if len(turns) >= 3:
            yield turns


class Artwork:
    def __init__(self, source, pixels_per_unit=100):
        bpy.ops.wm.read_factory_settings(use_empty=True)
        self.unit = pixels_per_unit
        image = bpy.data.images.load(str(Path(source).resolve()))
        image.pack()
        self.width, self.height = image.size
        self.rgba = np.empty((self.height, self.width, 4), dtype=np.float32)
        image.pixels.foreach_get(self.rgba.reshape(-1))
        if image.is_float:
            rgb, alpha = self.rgba[:, :, :3], self.rgba[:, :, 3:]
            np.divide(rgb, alpha, out=rgb, where=alpha > 0)
            np.clip(rgb, 0, 1, out=rgb)
            rgb[:] = np.where(rgb <= 0.0031308, 12.92*rgb, 1.055*rgb**(1/2.4)-0.055)
        self.front = bpy.data.materials.new("Artwork")
        self.front.use_nodes = True
        tree = self.front.node_tree
        shader = tree.nodes.get("Principled BSDF")
        texture = tree.nodes.new("ShaderNodeTexImage")
        texture.image = image
        texture.interpolation = "Closest"
        emission = tree.nodes.new("ShaderNodeEmission")
        tree.links.new(texture.outputs["Color"], emission.inputs["Color"])
        tree.links.new(emission.outputs[0], tree.nodes.get("Material Output").inputs["Surface"])
        tree.nodes.remove(shader)
        scene = bpy.context.scene
        scene.render.engine = "CYCLES"
        scene.cycles.samples = 4
        scene.cycles.use_denoising = False
        scene.cycles.pixel_filter_type = "BOX"
        scene.render.film_transparent = True
        scene.render.image_settings.color_mode = "RGBA"
        scene.view_settings.view_transform = "Standard"
        bpy.ops.object.camera_add(location=(0, 0, max(self.width,self.height)/self.unit + 10))
        scene.camera = bpy.context.object
        scene.camera.data.type = "ORTHO"
        scene.camera.data.sensor_fit = "HORIZONTAL"
        scene.camera.data.ortho_scale = self.width / self.unit

    def solid(self, name, z0, z1, mask=None, side_rgb=(0.18,0.10,0.06)):
        if z1 <= z0:
            raise ValueError("Expected positive thickness")
        alpha = self.rgba[:, :, 3] >= 0.5
        if mask is not None:
            alpha &= np.asarray(mask, dtype=bool)
        curve = bpy.data.curves.new(name, "CURVE")
        curve.dimensions = "2D"
        curve.fill_mode = "BOTH"
        curve.extrude = (z1-z0)/2
        for ring in contours(alpha):
            spline = curve.splines.new("POLY")
            spline.points.add(len(ring)-1)
            coords = np.ones((len(ring),4), dtype=np.float32)
            coords[:, :2] = (np.asarray(ring) - [self.width,self.height]) / (2*self.unit)
            coords[:, 2] = 0
            spline.points.foreach_set("co", coords.ravel())
            spline.use_cyclic_u = True
        if not curve.splines:
            raise ValueError("Empty mask: " + name)
        obj = bpy.data.objects.new(name, curve)
        bpy.context.collection.objects.link(obj)
        obj.location.z = (z0+z1)/2
        graph = bpy.context.evaluated_depsgraph_get()
        mesh = bpy.data.meshes.new_from_object(obj.evaluated_get(graph))
        bpy.data.objects.remove(obj, do_unlink=True)
        bpy.data.curves.remove(curve)
        bm = bmesh.new()
        bm.from_mesh(mesh)
        bmesh.ops.remove_doubles(bm, verts=bm.verts[:], dist=0.000001)
        bmesh.ops.recalc_face_normals(bm, faces=bm.faces[:])
        bm.to_mesh(mesh)
        bm.free()
        mesh.update()
        wall = bpy.data.materials.new(name + " sides")
        wall.diffuse_color = (*side_rgb, 1)
        wall.use_nodes = True
        wall.node_tree.nodes.get("Principled BSDF").inputs["Base Color"].default_value = wall.diffuse_color
        mesh.materials.append(wall)
        mesh.materials.append(self.front)
        while mesh.uv_layers:
            mesh.uv_layers.remove(mesh.uv_layers[0])
        uv = mesh.uv_layers.new(name="UVMap")
        uv.active_render = True
        for face in mesh.polygons:
            if face.normal.z > 0.99:
                face.material_index = 1
            for i in face.loop_indices:
                p = mesh.vertices[mesh.loops[i].vertex_index].co
                uv.data[i].uv = (p.x*self.unit/self.width+0.5, p.y*self.unit/self.height+0.5)
        obj = bpy.data.objects.new(name, mesh)
        obj.location.z = (z0+z1)/2
        bpy.context.collection.objects.link(obj)
        return obj

    def publish(self, name, render="front.png", threads=3):
        ye_scene.publish(name, render, self.width, self.height, studio=False, threads=threads)

import bpy
from math import cos, sin, tau
from mathutils import Vector


def material(name, rgb, metallic=0.0, roughness=0.45):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    mat.diffuse_color = (*rgb, 1.0)
    bsdf = mat.node_tree.nodes.get("Principled BSDF")
    bsdf.inputs["Base Color"].default_value = mat.diffuse_color
    bsdf.inputs["Metallic"].default_value = metallic
    bsdf.inputs["Roughness"].default_value = roughness
    return mat


def finish(name, mat, bevel):
    obj = bpy.context.object
    obj.name = name
    if mat:
        obj.data.materials.append(mat)
    if bevel > 0:
        edge = obj.modifiers.new("Round edges", "BEVEL")
        edge.width = bevel
        edge.segments = 3
        edge.harden_normals = True
        obj.modifiers.new("Normals", "WEIGHTED_NORMAL")
    return obj


def box(name, center, size, mat=None, bevel=0.0):
    bpy.ops.mesh.primitive_cube_add(size=1, location=center)
    obj = bpy.context.object
    obj.dimensions = size
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
    return finish(name, mat, bevel)


def cylinder(name, center, radius, height, mat=None, bevel=0.0, sides=48):
    bpy.ops.mesh.primitive_cylinder_add(vertices=sides, radius=radius, depth=height, location=center)
    return finish(name, mat, bevel)


class Batch:
    def __init__(self):
        self.parts = {}

    def mesh(self, vertices, faces, mat):
        points, polygons = self.parts.setdefault(mat, ([], []))
        offset = len(points)
        points.extend(tuple(p) for p in vertices)
        polygons.extend(tuple(i + offset for i in f) for f in faces)

    def box(self, center, size, mat):
        x, y, z = center
        a, b, c = (v / 2 for v in size)
        points = [(x + i*a, y + j*b, z + k*c) for k in (-1, 1)
                  for i, j in [(-1,-1),(1,-1),(1,1),(-1,1)]]
        self.mesh(points, [(3,2,1,0),(4,5,6,7),(0,1,5,4),(1,2,6,5),(2,3,7,6),(3,0,4,7)], mat)

    def rod(self, start, end, radius, mat, sides=10):
        a, b = Vector(start), Vector(end)
        if sides < 3 or radius <= 0 or a == b:
            raise ValueError("A rod requires nonzero length, positive radius and at least three sides")
        axis = (b - a).normalized()
        u = axis.orthogonal().normalized() * radius
        v = axis.cross(u)
        ring = [u*cos(tau*i/sides) + v*sin(tau*i/sides) for i in range(sides)]
        faces = [tuple(reversed(range(sides))), tuple(range(sides, sides*2))]
        for i in range(sides):
            j = (i + 1) % sides
            faces.append((i, j, j + sides, i + sides))
        self.mesh([p + d for p in (a, b) for d in ring], faces, mat)

    def finish(self, name="Batch"):
        result = []
        for mat, (points, faces) in self.parts.items():
            data = bpy.data.meshes.new(name + " " + mat.name)
            data.from_pydata(points, [], faces)
            data.materials.append(mat)
            data.update()
            obj = bpy.data.objects.new(data.name, data)
            bpy.context.collection.objects.link(obj)
            result.append(obj)
        self.parts.clear()
        return result

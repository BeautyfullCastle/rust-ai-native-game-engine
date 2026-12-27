"""Exports the .glb files of this folder with Blender's own glTF exporter.

Run once per version; every export option keeps its default unless named here:
    blender -b --python generate.py -- 4.0      (Debian/Ubuntu package, needs python3-numpy)
    python generate.py 5.3                      (with `pip install bpy==5.3.1`)
The committed files are the test input, so Blender is not needed to run tests.
All content is made here from Blender primitives and a computed gradient.
"""
import os
import sys
import tempfile

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
VERSION = sys.argv[-1]


def scene(startup=False):
    """The startup scene (cube, light, camera), or an empty one."""
    bpy.ops.wm.read_factory_settings()
    if not startup:
        for item in list(bpy.data.objects):
            bpy.data.objects.remove(item)


def export(name, **options):
    path = os.path.join(HERE, f"{name}-{VERSION}.glb")
    bpy.ops.export_scene.gltf(filepath=path, export_format="GLB", **options)


def cube():
    bpy.ops.mesh.primitive_cube_add()
    item = bpy.context.object
    material = bpy.data.materials.new("Paint")
    material.use_nodes = True
    item.data.materials.append(material)
    nodes = material.node_tree.nodes
    return item, material.node_tree, next(n for n in nodes if n.type == "BSDF_PRINCIPLED")


def texture(tree, name, kind, folder, target, data=False):
    image = bpy.data.images.new(name, 8, 8)
    image.pixels = [v for y in range(8) for x in range(8) for v in (x / 7, y / 7, 0.25, 1.0)]
    path = os.path.join(folder, f"{name}.{kind.lower()}")
    image.filepath_raw, image.file_format = path, kind
    image.save()
    bpy.data.images.remove(image)
    node = tree.nodes.new("ShaderNodeTexImage")
    node.image = bpy.data.images.load(path)
    if data:
        node.image.colorspace_settings.name = "Non-Color"
    tree.links.new(node.outputs["Color"], target)
    return node


def main():
    scene(startup=True)
    export("startup")
    export("lights", export_lights=True, export_cameras=True)
    with tempfile.TemporaryDirectory() as folder:
        scene()
        item, tree, shader = cube()
        texture(tree, "base", "PNG", folder, shader.inputs["Base Color"])
        split = tree.nodes.new("ShaderNodeSeparateColor")
        texture(tree, "surface", "PNG", folder, split.inputs[0], data=True)
        tree.links.new(split.outputs["Green"], shader.inputs["Roughness"])
        tree.links.new(split.outputs["Blue"], shader.inputs["Metallic"])
        bump = tree.nodes.new("ShaderNodeNormalMap")
        texture(tree, "normal", "PNG", folder, bump.inputs["Color"], data=True)
        tree.links.new(bump.outputs["Normal"], shader.inputs["Normal"])
        item.data.uv_layers.new(name="Second")
        item.keyframe_insert("location", frame=1)
        export("textured")

        scene()
        _, tree, shader = cube()
        texture(tree, "photo", "JPEG", folder, shader.inputs["Base Color"])
        export("jpeg")

        scene()
        item, tree, shader = cube()
        while item.data.uv_layers:
            item.data.uv_layers.remove(item.data.uv_layers[0])
        texture(tree, "base", "PNG", folder, shader.inputs["Base Color"])
        export("no-uv")


main()

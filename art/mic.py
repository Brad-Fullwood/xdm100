"""Models the RØDE XDM-100 in its PSM1 shock mount and renders the picture of the Sound page.

    blender -b -P art/mic.py -- <folder> [width] [samples] [body,voice,ring]

It writes `body.png` (studio light), `voice.png` (light from inside the head) and `ring.png` (light
at the tail). The last two are white with the light in the alpha channel, and the window tints them.

RØDE's own product photos may not be passed on, so the model is built here from measurements: the
data sheet gives 52 x 213 mm, and the other sizes are read off photos at that scale. All lengths are
in millimetres, `t` counts from the mouth end, and angle 0 is the side with the knob.
"""
import math
import sys
from pathlib import Path

import bpy
import numpy as np
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Matrix, Vector

args = sys.argv[sys.argv.index("--") + 1:]
OUT = Path(args[0]).resolve()
WIDTH = int(args[1]) if len(args) > 1 else 540
SAMPLES = int(args[2]) if len(args) > 2 else 32
LAYERS = args[3].split(",") if len(args) > 3 else ["body", "voice", "ring"]
ROOT = Path(__file__).resolve().parent.parent
FONT = ROOT / "crates/gui/assets/fonts/BarlowCondensed-Bold.ttf"

# The pose: the mouth points left, towards the viewer and a little up.
YAW, PITCH, ROLL = 43.0, 7.0, 6.0
PIVOT = 128.0
# The picture's height for a width of 1, and where in it the tail is. `hero.rs` starts the light there.
TALL, TAIL_X, TAIL_Y = 0.9375, 0.80, 0.366

bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
mic = bpy.data.objects.new("mic", None)
scene.collection.objects.link(mic)


def material(name, colour, rough=0.45, metal=0.0, coat=0.0, grain=0.0, glow=None):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nodes, links = m.node_tree.nodes, m.node_tree.links
    b = nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*colour, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Metallic"].default_value = metal
    b.inputs["Coat Weight"].default_value = coat
    if glow:
        b.inputs["Emission Color"].default_value = (*glow[0], 1)
        b.inputs["Emission Strength"].default_value = glow[1]
    if grain:
        noise, bump = nodes.new("ShaderNodeTexNoise"), nodes.new("ShaderNodeBump")
        noise.inputs["Scale"].default_value = 2.6
        noise.inputs["Detail"].default_value = 2.0
        bump.inputs["Strength"].default_value = grain
        bump.inputs["Distance"].default_value = 0.12
        where = nodes.new("ShaderNodeTexCoord")
        links.new(where.outputs["Object"], noise.inputs["Vector"])
        links.new(noise.outputs["Fac"], bump.inputs["Height"])
        links.new(bump.outputs["Normal"], b.inputs["Normal"])
    return m


BLACK = material("powder coat", (0.019, 0.019, 0.021), rough=0.38, metal=0.3, grain=0.3)
MOUNT = material("mount", (0.030, 0.030, 0.033), rough=0.36, metal=0.3)
WIRE = material("wire", (0.030, 0.030, 0.032), rough=0.36, metal=0.7)
FOAM = material("foam", (0.42, 0.006, 0.010), rough=0.9, glow=((0.5, 0.0, 0.006), 0.10))
RED = material("red metal", (0.80, 0.012, 0.022), rough=0.24, metal=0.65, coat=0.4)
CORD = material("cord", (0.050, 0.050, 0.054), rough=0.62)
STEEL = material("steel", (0.62, 0.62, 0.64), rough=0.25, metal=1.0)
INK = material("print", (0.85, 0.85, 0.85), rough=0.6, glow=((1, 1, 1), 0.12))
HOLE = material("hole", (0.002, 0.002, 0.002), rough=0.9)
TAIL = material("tail light", (0.02, 0.02, 0.02), rough=0.5)


def add(obj, mat=None, parent=mic):
    if obj.name not in scene.collection.objects:
        scene.collection.objects.link(obj)
    if mat:
        obj.data.materials.append(mat)
    obj.parent = parent
    return obj


def mesh(name, points, faces, mats, which=None, smooth=True, parent=mic):
    data = bpy.data.meshes.new(name)
    data.from_pydata(np.asarray(points).tolist(), [], np.asarray(faces).tolist())
    for m in mats:
        data.materials.append(m)
    if which is not None:
        data.polygons.foreach_set("material_index", np.asarray(which, dtype=np.int32))
    if smooth:
        data.polygons.foreach_set("use_smooth", np.ones(len(data.polygons), dtype=bool))
    data.update()
    return add(bpy.data.objects.new(name, data), parent=parent)


def at(angle, r, t):
    """A point of the mic: angle in degrees from the knob, distance from the axis, place from the mouth."""
    a = math.radians(angle)
    return Vector((r * math.cos(a), r * math.sin(a), PIVOT - t))


def lathe(name, profile, mats, step=0.4, turns=720, shape=None, pick=None):
    """Turns a profile of (t, r) round the axis. `shape(angle, t, r)` may press marks into it."""
    line = []
    for (t0, r0), (t1, r1) in zip(profile, profile[1:]):
        n = max(1, int(math.hypot(t1 - t0, r1 - r0) / step))
        line += [(t0 + (t1 - t0) * i / n, r0 + (r1 - r0) * i / n) for i in range(n)]
    line.append(profile[-1])
    t, r = np.array(line).T
    angle = np.linspace(-180, 180, turns, endpoint=False)
    A, T = np.meshgrid(angle, t)
    R = np.repeat(r[:, None], turns, 1)
    if shape:
        R = shape(A, T, R)
    a = np.radians(A)
    points = np.stack([R * np.cos(a), R * np.sin(a), PIVOT - T], -1).reshape(-1, 3)
    i, j = np.meshgrid(np.arange(len(t) - 1), np.arange(turns), indexing="ij")
    k = (j + 1) % turns
    faces = np.stack([i * turns + j, (i + 1) * turns + j, (i + 1) * turns + k, i * turns + k], -1).reshape(-1, 4)
    which = pick(A, T)[:-1].reshape(-1) if pick else None
    return mesh(name, points, faces, mats, which)


def ease(x):
    x = np.clip(x, 0, 1)
    return x * x * (3 - 2 * x)


def arc(t, r, radius, start, end, n=10):
    """Points of a rounded edge, angles measured from the outside towards the tail."""
    return [
        (t + radius * math.sin(math.radians(a)), r + radius * math.cos(math.radians(a)))
        for a in np.linspace(start, end, n)
    ]


def tube(name, points, r, mat, parent=mic, closed=False, smooth=False, resolution=4):
    data = bpy.data.curves.new(name, "CURVE")
    data.dimensions = "3D"
    data.bevel_depth = r
    data.bevel_resolution = resolution
    data.use_fill_caps = True
    line = data.splines.new("NURBS" if smooth else "POLY")
    line.points.add(len(points) - 1)
    for p, q in zip(line.points, points):
        p.co = (*q, 1)
    line.use_cyclic_u = closed
    if smooth:
        line.use_endpoint_u = True
        line.order_u = 3
    return add(bpy.data.objects.new(name, data), mat, parent)


# --- The head: two windows of woven wire over red foam, and the dome at the mouth. ---
WINDOWS = [(14.0, 37.0), (42.5, 65.0)]
HEAD, BODY = 26.0, 25.1


def window(A, T):
    """How far a point is inside a window, in mm. Bars stand at 90 degrees to either side of the knob."""
    side = (np.abs(((A + 90) % 180) - 90)) * math.pi / 180 * HEAD
    half = math.pi / 2 * HEAD - 3.7
    best = np.full(A.shape, -99.0)
    for top, end in WINDOWS:
        dx, dy = side - (half - 2.6), np.abs(T - (top + end) / 2) - ((end - top) / 2 - 2.6)
        out = np.hypot(np.maximum(dx, 0), np.maximum(dy, 0)) + np.minimum(np.maximum(dx, dy), 0) - 2.6
        best = np.maximum(best, -out)
    return best


def head_shape(A, T, R):
    return R - 2.7 * ease(window(A, T) / 0.5)


head = [(8.4, 25.4)] + arc(9.0, HEAD - 0.6, 0.6, -80, 0) + [(73.6, HEAD)] + arc(73.9, HEAD - 0.6, 0.6, 0, 90) + [(74.5, 24.6)]
lathe("head", head, [BLACK, FOAM], step=0.25, shape=head_shape, pick=lambda A, T: (window(A, T) > 0.45).astype(int))

PITCH_WIRE, THICK = 2.15, 0.36
count = 2 * round(math.pi * 25 / PITCH_WIRE)
for top, end in WINDOWS:
    rows = round((end - top + 2) / PITCH_WIRE)
    for i in range(count):
        a, line = i * 360 / count, []
        if abs(((a + 90) % 180) - 90) > 88:
            continue
        for k in range(rows * 6 + 1):
            t = top - 1 + k / 6 * PITCH_WIRE
            line.append(at(a, 25.0 + 0.36 * math.cos(math.pi * k / 6 + math.pi * i), t))
        tube("wire", line, THICK, WIRE, resolution=1)
    for j in range(rows + 1):
        t = top - 1 + j * PITCH_WIRE
        line = [
            at(k * 360 / (count * 5), 25.0 - 0.36 * math.cos(math.pi * k / 5 + math.pi * j), t)
            for k in range(count * 5)
        ]
        tube("wire", line, THICK, WIRE, closed=True, resolution=1)

lathe("red ring", [(8.6, 25.6), (6.9, 25.6), (6.3, 25.2), (5.9, 24.5), (5.9, 22.6), (7.0, 22.4)], [RED], step=0.2)


def dome(r):
    """The mouth is nearly flat and falls away at its edge."""
    return 6.4 * (max(0.0, r) / 23.0) ** 5 + 0.6 * (r / 23.0) ** 2


lathe("foam", [(7.5, 22.0)] + [(dome(r) + 1.5, r) for r in np.linspace(21.5, 0.01, 24)], [FOAM])
for turn in (0, 1):
    for i in range(-10, 11):
        off, line = i * PITCH_WIRE, []
        reach = math.sqrt(max(0.0, 22.9**2 - off**2))
        n = int(reach / PITCH_WIRE * 5)
        for k in range(-n, n + 1):
            s = k / 5 * PITCH_WIRE
            wave = 0.34 * math.cos(math.pi * k / 5 + math.pi * (i + turn))
            x, y = (s, off) if turn else (off, s)
            c = math.cos(math.radians(18))
            d = math.sin(math.radians(18))
            line.append(Vector((x * c - y * d, x * d + y * c, PIVOT - dome(math.hypot(x, y)) + wave)))
        if len(line) > 2:
            tube("dome wire", line, THICK, WIRE, resolution=1)

# --- The body: eight slanted grips on either side, pressed in, and a rounded tail. ---
def body_shape(A, T, R):
    side = np.abs(A)
    x = side * math.pi / 180 * BODY
    # A grip runs from low beside the knob to high at the back.
    x0, x1 = math.radians(41) * BODY, math.radians(133) * BODY
    deep = np.zeros(A.shape)
    for i in range(8):
        low, rise = 111.0 + 12.4 * i, 24.0
        dx, dy = x1 - x0, -rise
        k = np.clip(((x - x0) * dx + (T - low) * dy) / (dx * dx + dy * dy), 0, 1)
        away = np.hypot(x - (x0 + k * dx), T - (low + k * dy))
        deep = np.maximum(deep, ease((3.3 - away) / 0.8))
    keep = ease((T - 80) / 3) * ease((196 - T) / 4)
    # The socket sits in a shallow dish.
    dish = np.hypot(A * math.pi / 180 * BODY, T - 109.0)
    return R - 2.1 * deep * keep - 0.9 * ease((7.6 - dish) / 0.8)


body = [(74.3, 24.4), (74.6, BODY), (191.5, BODY)] + arc(191.5, BODY - 10.5, 10.5, 0, 88, 18) + [(202.0, 13.5)]
lathe("body", body, [BLACK], step=0.28, turns=1080, shape=body_shape)
lathe("neck", [(201.5, 13.8), (204.0, 13.8), (204.2, 13.0), (204.4, 9.8)], [BLACK])
lathe("thread", [(203, 9.8), (212.5, 9.8), (213, 9.2), (213, 7.5), (210, 7.4)], [STEEL], step=0.12, turns=180,
      shape=lambda A, T, R: R - 0.25 * np.sin(2 * math.pi * (T + A / 360) / 0.9))
# The one part the real one has not: a thin line of light round the tail, which shows live or muted from this side.
# The real mic has its light on the other side.
lathe("tail light", [(208.2, 21.0), (208.2, 23.2), (210.4, 23.2), (210.4, 21.0)], [TAIL], step=0.5)


def button(name, angle, t, profile, mats, pick=None):
    """A round part that stands on the body. The profile is (distance from the middle, height)."""
    n, k = 96, len(profile)
    where = Matrix.Translation(at(angle, BODY, t)) @ Matrix.Rotation(math.radians(angle), 4, "Z") @ Matrix.Rotation(math.radians(90), 4, "Y")
    points = [where @ Vector((r * math.cos(2 * math.pi * j / n), r * math.sin(2 * math.pi * j / n), h))
              for r, h in profile for j in range(n)]
    faces = [(i * n + j, i * n + (j + 1) % n, (i + 1) * n + (j + 1) % n, (i + 1) * n + j) for i in range(k - 1) for j in range(n)]
    which = [pick(i) if pick else 0 for i in range(k - 1) for _ in range(n)]
    mesh(name, points, faces, mats, which)
    return where


KNOB_T = 92.5
where = button("knob", 0, KNOB_T, [(6.9, -1), (6.9, 0.1), (6.4, 0.5), (6.2, 0.6), (5.7, 7.4), (5.5, 7.8), (5.1, 8.0), (4.2, 7.7), (0.01, 7.6)], [BLACK])
turn = math.radians(-35)
tube("pointer", [where @ Vector((-r * math.cos(turn), r * math.sin(turn), 7.95)) for r in (2.0, 4.6)], 0.42, INK)


def dot(angle, t, r):
    button("dot", angle, t, [(r, 0.02), (r, 0.10), (0.01, 0.11)], [INK])


for i in range(8):
    a = math.radians(-155 + i * 44.3)
    dot(math.degrees(8.9 * math.sin(a) / BODY), KNOB_T - 8.9 * math.cos(a), 0.45 + 0.06 * i)
button("socket", 0, 109, [(6.6, -1.2), (6.6, 0.4), (6.1, 0.8), (4.6, 0.5), (3.1, 0.3), (2.9, 0.7), (2.3, 0.7), (2.2, -0.5), (0.01, -0.5)],
       [RED, STEEL, HOLE], lambda i: 0 if i < 4 else 1 if i < 7 else 2)


def on_body(x, y, t, lift=0.12):
    """A flat drawing laid on the body: x to the right, y towards the mouth, in mm."""
    return at(math.degrees(x / BODY), BODY + lift, t - y)


tube("headphones", [on_body(1.5 * math.cos(a), 1.5 * math.sin(a), 120) for a in np.linspace(0, math.pi, 13)], 0.22, INK)
for s in (-1, 1):
    tube("headphones", [on_body(1.5 * s, 0.0, 120), on_body(1.5 * s, -1.3, 120)], 0.42, INK)


def words(text, x, t, size, mat):
    data = bpy.data.curves.new(text, "FONT")
    data.body, data.size = text, size
    data.font = bpy.data.fonts.load(str(FONT), check_existing=True)
    data.align_x, data.align_y = "CENTER", "CENTER"
    flat = bpy.data.objects.new(text, data)
    scene.collection.objects.link(flat)
    bpy.context.view_layer.update()
    solid = bpy.data.meshes.new_from_object(flat.evaluated_get(bpy.context.evaluated_depsgraph_get()))
    scene.collection.objects.unlink(flat)
    for v in solid.vertices:
        v.co = on_body(x + v.co.x, v.co.y, t, 0.16)
    solid.materials.clear()
    add(bpy.data.objects.new(text, solid), mat)


def plate(x0, x1, t0, t1, mat, lift):
    n = 24
    points = [on_body(x0 + (x1 - x0) * i / n, 0, t, lift) for i in range(n + 1) for t in (t0, t1)]
    mesh("plate", points, [(2 * i, 2 * i + 1, 2 * i + 3, 2 * i + 2) for i in range(n)], [mat])


LABEL_T = 159.0
plate(-11.6, 11.6, LABEL_T - 2.7, LABEL_T + 2.7, INK, 0.05)
plate(-11.2, 2.4, LABEL_T - 2.3, LABEL_T + 2.3, HOLE, 0.09)
words("XDM", -4.4, LABEL_T, 5.4, INK)
words("100", 7.0, LABEL_T, 5.4, HOLE)

# --- The PSM1 shock mount: four bowed posts through a ring, cords, and a cradle that holds the tail. ---
WAIST, RING = 152.0, 57.0
# Seen from the front, a hook of the cradle stands in line with the knob on the real one.
CRADLE = 0.0


def strip(name, line, widths, thick, side, mat=MOUNT):
    """A flat bar along `line`. `side` gives the direction of its width at each point."""
    points, n = [], len(line)
    for i, p in enumerate(line):
        along = (line[min(i + 1, n - 1)] - line[max(i - 1, 0)]).normalized()
        s = side(i).normalized()
        out = along.cross(s).normalized()
        w, h = widths[i] / 2, thick / 2
        points += [p + s * a * w + out * b * h for a, b in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    faces = [(4 * i + a, 4 * i + (a + 1) % 4, 4 * i + 4 + (a + 1) % 4, 4 * i + 4 + a) for i in range(n - 1) for a in range(4)]
    faces += [(3, 2, 1, 0), tuple(4 * (n - 1) + a for a in range(4))]
    obj = mesh(name, points, faces, [mat], smooth=False)
    edge = obj.modifiers.new("edge", "BEVEL")
    edge.width, edge.segments, edge.limit_method = 0.7, 3, "ANGLE"
    edge.angle_limit = math.radians(50)
    obj.modifiers.new("shade", "WEIGHTED_NORMAL")
    return obj


def hoop(name, r, t, wide, high):
    lathe(name, [(t - high / 2 + 0.5, r - wide / 2), (t - high / 2, r - wide / 2 + 0.5), (t - high / 2, r + wide / 2 - 0.5),
                 (t - high / 2 + 0.5, r + wide / 2), (t + high / 2 - 0.5, r + wide / 2), (t + high / 2, r + wide / 2 - 0.5),
                 (t + high / 2, r - wide / 2 + 0.5), (t + high / 2 - 0.5, r - wide / 2), (t - high / 2 + 0.5, r - wide / 2)],
          [MOUNT], step=2.0, turns=256)


def post_r(t):
    return RING + 1.5 + 13.0 * (abs(t - WAIST) / 68.0) ** 1.35


POSTS = [CRADLE + 45 + 90 * i for i in range(4)]
HOOKS = [CRADLE + 90 * i for i in range(4)]
TOP, END = 86.0, 222.0
hoop("ring", RING, WAIST, 4.0, 6.6)
hoop("inner ring", 38.5, WAIST - 1.0, 3.4, 4.6)
for a in POSTS:
    line = [at(a, post_r(t), t) for t in np.linspace(TOP, END, 40)]
    across = at(a + 90, 1, PIVOT)
    strip("post", line, [6.4 + 1.6 * math.exp(-((t - WAIST) / 16) ** 2) for t in np.linspace(TOP, END, 40)], 5.2, lambda i: across)
UPPER, LOWER, HOOK_R = 130.0, 180.0, 36.5
for a in HOOKS:
    across = at(a + 90, 1, PIVOT)
    arm = [at(a, r, t) for r, t in [(35, 128), (35, 140), (35, 160), (35, 180), (34.4, 190), (32, 197), (28.5, 201), (24, 203), (18, 203.5)]]
    strip("arm", arm, [5.4] * len(arm), 3.6, lambda i: across)
    # The cords sit in hooks that bend outwards.
    for t, way in ((UPPER, -1), (LOWER, 1)):
        hook = [at(a, r, t + way * d) for r, d in [(35, -3.5), (36.4, -1.0), (38.4, 1.2), (40.4, 0.4), (41.0, -3.2)]]
        strip("hook", hook, [5.0] * 5, 2.4, lambda i: across)
hoop("cradle base", 20.0, 204.0, 7.0, 3.6)
lathe("knurl", [(206, 15), (206, 22.0), (206.4, 22.6), (212.6, 22.6), (213, 22.0), (213, 12), (209, 11.5)], [MOUNT], step=0.6, turns=720,
      shape=lambda A, T, R: R - np.where(R > 21.5, 0.45 * (0.5 + 0.5 * np.sign(np.sin(np.radians(A) * 64))), 0))

for i, a in enumerate(POSTS):
    for t, hook_t in ((TOP + 3.0, UPPER), (END - 3.0, LOWER)):
        for s in (-1, 1):
            # Two cords lie side by side between each post and hook.
            for d in (-1.25, 1.25):
                hook = at(a + 45 * s, 38.6, hook_t + d * 0.5) + at(a + 45 * s + 90, d * 0.9 - 1.8 * s, PIVOT)
                top = at(a, post_r(t) - 3.4 + d * 0.6, t + d) + at(a + 90, 1.6 * s, PIVOT)
                tube("cord", [top, hook], 1.05, CORD)
        tube("cord end", [at(a, post_r(t) - 3.4, t) + at(a + 90, d, PIVOT) for d in (-3.6, 3.6)], 1.5, CORD)

# --- The pose, and the stand that comes from below. ---
yaw, pitch = math.radians(YAW), math.radians(PITCH)
mouth = Vector((-math.cos(yaw) * math.cos(pitch), -math.sin(yaw) * math.cos(pitch), math.sin(pitch)))
face = Vector((0, -1, 0))
face = (face - mouth * face.dot(mouth)).normalized()
face = Matrix.Rotation(math.radians(ROLL), 3, mouth) @ face
other = mouth.cross(face)
mic.matrix_world = Matrix((face, other, mouth)).transposed().to_4x4()

down = Vector((0, 0, -1))
down = (down - mouth * down.dot(mouth)).normalized()
spot = mouth * (PIVOT - WAIST) + down * (RING + 2)
aside = mouth.cross(down).normalized()


def bar(name, a, b, wide, deep, mat):
    along = (b - a).normalized()
    line = [a + (b - a) * i / 4 for i in range(5)]
    obj = strip(name, line, [wide] * 5, deep, lambda i: aside, mat)
    obj.parent = None
    return obj


bar("bracket", spot - down * 1.0, spot + down * 9, 15, 13, MOUNT)
hinge = spot + down * 13
tube("hinge", [hinge - aside * 10, hinge + aside * 10], 7.0, MOUNT, parent=None)
tube("hinge pin", [hinge - aside * 10.8, hinge + aside * 10.8], 3.6, STEEL, parent=None)
straight = Vector((0, 0, -1))
tube("socket", [hinge + straight * 4, hinge + straight * 26], 8.0, MOUNT, parent=None)
tube("nut", [hinge + straight * 26, hinge + straight * 33], 9.0, STEEL, parent=None)
tube("stand", [hinge + straight * 30, hinge + straight * 260], 6.2, MOUNT, parent=None)

# --- Camera, light and layers. ---
cam = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
scene.collection.objects.link(cam)
scene.camera = cam
cam.data.lens, cam.data.sensor_width = 77, 36
cam.data.clip_end = 5000
target = Vector((-5, 0, -14))
cam.location = target + Vector((0, -515, 70))
cam.rotation_euler = (target - cam.location).to_track_quat("-Z", "Y").to_euler()


scene.render.resolution_x, scene.render.resolution_y = WIDTH, round(WIDTH * TALL)
bpy.context.view_layer.update()
seen = world_to_camera_view(scene, cam, mic.matrix_world @ at(0, 0, 213))
# A lens shift moves the picture without changing the view.
cam.data.shift_x += seen.x - TAIL_X
cam.data.shift_y += (seen.y - (1 - TAIL_Y)) * TALL


def light(name, place, size, power, colour=(1, 1, 1), look=Vector((0, 0, 0))):
    data = bpy.data.lights.new(name, "AREA")
    data.shape, data.size, data.size_y = "RECTANGLE", *size
    data.energy, data.color = power * 1e4, colour
    obj = bpy.data.objects.new(name, data)
    scene.collection.objects.link(obj)
    obj.location = place
    obj.rotation_euler = (look - Vector(place)).to_track_quat("-Z", "Y").to_euler()
    return obj


LIGHTS = [
    light("top", (-40, -60, 330), (420, 110), 230),
    light("front", (-330, -300, 110), (90, 330), 130, (1.0, 0.95, 0.9)),
    light("rim", (280, 210, 170), (120, 380), 330, (0.86, 0.93, 1.0)),
    light("under", (120, -190, -260), (300, 80), 26, (1.0, 0.9, 0.82)),
    light("fill", (180, -420, 60), (90, 260), 26),
]
# Behind the tail, so that the mount catches the colour of the state.
tail = bpy.data.lights.new("tail", "POINT")
tail.energy, tail.shadow_soft_size = 1.6e6, 6
behind = bpy.data.objects.new("tail", tail)
scene.collection.objects.link(behind)
behind.location = mic.matrix_world @ at(0, 0, 226)
scene.world = bpy.data.worlds.new("world")
scene.world.use_nodes = True
back = scene.world.node_tree.nodes["Background"]
back.inputs["Color"].default_value = (0.5, 0.52, 0.56, 1)

scene.render.engine = "CYCLES"
scene.cycles.samples = SAMPLES
scene.cycles.use_denoising = True
scene.cycles.max_bounces = 6
scene.render.film_transparent = True
scene.render.image_settings.color_mode = "RGBA"
scene.view_settings.view_transform = "Standard"
OUT.mkdir(parents=True, exist_ok=True)


def shine(mat, strength):
    b = mat.node_tree.nodes["Principled BSDF"]
    b.inputs["Emission Color"].default_value = (1, 1, 1, 1)
    b.inputs["Emission Strength"].default_value = strength


def render(name):
    lit = name == "body"
    back.inputs["Strength"].default_value = 0.22 if lit else 0.0
    for l in LIGHTS:
        l.hide_render = not lit
    behind.hide_render = name != "ring"
    if not lit:
        for m, strength in ((FOAM, 1.5 if name == "voice" else 0.0), (TAIL, 3.0 if name == "ring" else 0.0), (INK, 0.0)):
            shine(m, strength)
        # The light is white, so the red parts must not colour it.
        for m in (RED, FOAM):
            m.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.3, 0.3, 0.3, 1)
    scene.render.filepath = str(OUT / f"{name}.png")
    bpy.ops.render.render(write_still=True)
    if not lit:
        picture = bpy.data.images.load(scene.render.filepath, check_existing=False)
        dots = np.empty(len(picture.pixels), dtype=np.float32)
        picture.pixels.foreach_get(dots)
        dots = dots.reshape(-1, 4)
        dots[:, 3] *= dots[:, :3].max(1)
        dots[:, :3] = 1
        picture.pixels.foreach_set(dots.reshape(-1))
        picture.filepath_raw = scene.render.filepath
        picture.file_format = "PNG"
        picture.save()


for name in LAYERS:
    render(name)

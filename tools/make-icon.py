"""Makes assets/drakonyx.ico from assets/drakonyx.svg. Needs Pillow:  python tools/make-icon.py
With a folder as argument it also puts a picture of every size on light and dark there."""
import io, math, struct, sys
import xml.etree.ElementTree as ET
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

ASSETS = Path(__file__).resolve().parent.parent / "assets"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
SMALL = 24  # up to here the simple drawing is used
NS = "{http://www.w3.org/2000/svg}"
root = ET.parse(ASSETS / "drakonyx.svg").getroot()


def rgb(s):
    return tuple(int(s[i:i + 2], 16) for i in (1, 3, 5))


def line(d):
    """The points of a path of M, Q and Z."""
    words, points, i = d.split(), [], 0
    while i < len(words):
        w = words[i]
        if w[0] == "M":
            points.append((float(w[1:]), float(words[i + 1])))
            i += 2
        elif w[0] == "Q":
            (ax, ay), (bx, by, cx, cy) = points[-1], [float(v) for v in [w[1:], *words[i + 1:i + 4]]]
            points += [((1 - t) ** 2 * ax + 2 * t * (1 - t) * bx + t * t * cx, (1 - t) ** 2 * ay + 2 * t * (1 - t) * by + t * t * cy)
                       for t in (n / 48 for n in range(1, 49))]
            i += 4
        elif w == "Z":
            i += 1
        else:
            sys.exit(f"cannot read {w} in the drawing")
    return points


def paint(fill, size):
    """A square full of a colour or a gradient."""
    if fill[0] == "#":
        return Image.new("RGB", (size, size), rgb(fill))
    g = next(e for e in root.iter(NS + "radialGradient") if e.get("id") == fill[5:-1])
    cx, cy, r = (float(g.get(k)) for k in ("cx", "cy", "r"))
    stops = [(float(s.get("offset")), rgb(s.get("stop-color"))) for s in g]
    out = Image.new("RGB", (size, size))

    def at(x, y):
        t = math.hypot((x + .5) * 256 / size - cx, (y + .5) * 256 / size - cy) / r
        for (a, c), (b, d) in zip(stops, stops[1:]):
            if t <= b:
                f = max(0, t - a) / (b - a)
                return tuple(round(p + (q - p) * f) for p, q in zip(c, d))
        return stops[-1][1]
    out.putdata([at(x, y) for y in range(size) for x in range(size)])
    return out


def draw(size):
    fine = 16 if size <= 64 else 4
    k = size * fine / 256
    colour, seen = Image.new("RGB", (size, size)), Image.new("L", (size, size))
    for e in next(g for g in root.iter(NS + "g") if g.get("id") == ("small" if size <= SMALL else "full")):
        mask = Image.new("L", (size * fine, size * fine))
        pen = ImageDraw.Draw(mask)
        if e.tag == NS + "circle":
            x, y, r = (float(e.get(a)) * k for a in ("cx", "cy", "r"))
            pen.ellipse((x - r, y - r, x + r, y + r), fill=255)
        else:
            pen.polygon([(x * k, y * k) for x, y in line(e.get("d"))], fill=255)
        mask = mask.resize((size, size), Image.BOX)
        # Where nothing was yet, the colour is not mixed with black: the edge only fades.
        colour.paste(paint(e.get("fill"), size), mask=ImageChops.lighter(mask, seen.point(lambda a: 0 if a else 255)))
        seen = ImageChops.lighter(seen, mask)
    colour.putalpha(seen)
    return colour


def entry(img):
    """PNG for 256 pixels, else a bitmap of 32 bits, which every part of Windows can read."""
    n = img.width
    if n == 256:
        out = io.BytesIO()
        img.save(out, "PNG", optimize=True)
        return out.getvalue()
    pixels = img.transpose(Image.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA")
    row = (n + 31) // 32 * 4
    alpha = img.getchannel("A").transpose(Image.FLIP_TOP_BOTTOM).tobytes()
    mask = bytearray(row * n)
    for i, a in enumerate(alpha):
        if a == 0:
            mask[i // n * row + i % n // 8] |= 128 >> i % n % 8
    return struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, len(pixels) + len(mask), 0, 0, 0, 0) + pixels + mask


images = [draw(n) for n in SIZES]
data = [entry(i) for i in images]
head, at = struct.pack("<HHH", 0, 1, len(data)), 6 + 16 * len(data)
for n, d in zip(SIZES, data):
    head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(d), at)
    at += len(d)
(ASSETS / "drakonyx.ico").write_bytes(head + b"".join(data))

if len(sys.argv) > 1:
    sheet = Image.new("RGB", (1240, 1000), (243, 243, 243))
    sheet.paste((32, 32, 32), (0, 500, 1240, 1000))
    ico = Image.open(ASSETS / "drakonyx.ico")
    for top in (0, 500):
        x = 10
        for n in SIZES:  # as they are, read back from the file
            i = ico.ico.getimage((n, n)).convert("RGBA")
            sheet.paste(i, (x, top + 10), i)
            x += n + 14
        x = 10
        for n in SIZES[:6]:  # and enlarged
            i = ico.ico.getimage((n, n)).convert("RGBA").resize((190, 190), Image.NEAREST)
            sheet.paste(i, (x, top + 290), i)
            x += 204
    sheet.save(Path(sys.argv[1]) / "icon.png")

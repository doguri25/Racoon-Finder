#!/usr/bin/env python3
"""Draws the app icon and writes every file the packages and the app use (development aid).

usage: python3 scripts/make-icons.py

Needs Pillow (10 or newer). The drawing is code, so the icon is the same on every run: a raccoon's
face on a rounded square of wine red.

Writes, from the repository root:
  installer/icons/app-<n>.png   n = 16 ... 1024, full-bleed (Windows, Linux, the window)
  installer/icons/app.ico       Windows: the .exe's icon and the installer's (16 ... 256)
  installer/icons/app.icns      macOS: the bundle's icon, on Apple's grid (a margin round it)
  crates/rf-ui/ui/app-icon.png  the windows' icon, 256 px
  crates/rf-ui/ui/tray-icon.png the tray's icon, 64 px (the system scales it)
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "installer" / "icons"
WINDOW_ICON = ROOT / "crates" / "rf-ui" / "ui" / "app-icon.png"
TRAY_ICON = ROOT / "crates" / "rf-ui" / "ui" / "tray-icon.png"

# Drawn this many times larger than 1024 px, then scaled down: smooth edges.
SCALE = 4
S = 1024 * SCALE

# Wine red, lighter at the top; the fur and the mask lean warm to go with it.
WINE_TOP = (146, 40, 76)
WINE_BOTTOM = (96, 18, 46)
FUR = (248, 243, 244)
FUR_SHADE = (226, 210, 216)
EAR = (96, 74, 86)
STRIPE = (172, 150, 160)
MASK = (44, 26, 36)
EYE = (255, 255, 255)
PUPIL = (26, 14, 20)
NOSE = (44, 26, 36)
NOSE_SHINE = (124, 96, 108)
SHADOW = (40, 8, 20)


def p(x):
    """A length on the 1024 grid, in drawing pixels."""
    return round(x * SCALE)


def box(cx, cy, rx, ry):
    return [p(cx - rx), p(cy - ry), p(cx + rx), p(cy + ry)]


def rounded_square(margin, radius):
    """The wine body: a vertical gradient inside a rounded square, on a clear canvas."""
    gradient = Image.new("RGBA", (S, S))
    top, bottom = WINE_TOP, WINE_BOTTOM
    for y in range(S):
        t = y / (S - 1)
        colour = tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)) + (255,)
        gradient.paste(colour, (0, y, S, y + 1))
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [p(margin), p(margin), p(1024 - margin), p(1024 - margin)], radius=p(radius), fill=255
    )
    body = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    body.paste(gradient, (0, 0), mask)
    return body


def face(canvas, shrink):
    """The raccoon's face, centred, `shrink` times its full-bleed size."""
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)

    def q(x, y):
        # Around the centre of the 1024 grid, scaled by `shrink`.
        return (p(512 + (x - 512) * shrink), p(512 + (y - 512) * shrink))

    def ell(cx, cy, rx, ry, fill):
        x0, y0 = q(cx - rx, cy - ry)
        x1, y1 = q(cx + rx, cy + ry)
        d.ellipse([x0, y0, x1, y1], fill=fill)

    def poly(points, fill):
        d.polygon([q(x, y) for x, y in points], fill=fill)

    # Ears: round, a light rim round a dark inside, behind the head.
    ell(318, 318, 104, 104, FUR_SHADE)
    ell(706, 318, 104, 104, FUR_SHADE)
    ell(326, 326, 70, 70, EAR)
    ell(698, 326, 70, 70, EAR)

    # Head: a wide, soft oval, a thin shade under the chin.
    ell(512, 566, 300, 254, FUR_SHADE)
    ell(512, 556, 298, 248, FUR)

    # Mask: one dark band over both eyes, wider at the eyes, with a stripe up the forehead.
    ell(392, 548, 118, 84, MASK)
    ell(632, 548, 118, 84, MASK)
    poly([(392, 482), (632, 482), (632, 600), (392, 600)], MASK)
    poly([(486, 600), (538, 600), (528, 640), (496, 640)], FUR)  # the bridge of the nose
    ell(512, 420, 26, 104, STRIPE)  # the stripe up the forehead

    # Eyes: white with a dark pupil and a highlight.
    ell(398, 548, 50, 50, EYE)
    ell(626, 548, 50, 50, EYE)
    ell(406, 556, 27, 27, PUPIL)
    ell(618, 556, 27, 27, PUPIL)
    ell(394, 542, 9, 9, EYE)
    ell(606, 542, 9, 9, EYE)

    # Muzzle and nose.
    ell(512, 690, 118, 82, (255, 255, 255))
    ell(512, 660, 40, 28, NOSE)
    ell(500, 652, 10, 6, NOSE_SHINE)

    canvas.alpha_composite(layer)


def soft_shadow(body, offset, blur):
    alpha = body.getchannel("A")
    shadow = Image.new("RGBA", (S, S), SHADOW + (0,))
    shadow.putalpha(alpha.point(lambda a: a * 0.35))
    shadow = shadow.filter(ImageFilter.GaussianBlur(p(blur)))
    out = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    out.alpha_composite(shadow, (0, p(offset)))
    out.alpha_composite(body)
    return out


def full_bleed():
    """Windows, Linux and the window: the rounded square fills the canvas but for a thin margin."""
    image = rounded_square(margin=24, radius=220)
    face(image, shrink=0.96)
    return image.resize((1024, 1024), Image.LANCZOS)


def apple_grid():
    """macOS: Apple's grid puts the body in 824 of 1024 px, with a shadow below."""
    body = rounded_square(margin=100, radius=185)
    face(body, shrink=0.78)
    return soft_shadow(body, offset=10, blur=14).resize((1024, 1024), Image.LANCZOS)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    flat = full_bleed()
    sizes = [16, 24, 32, 48, 64, 128, 256, 512, 1024]
    for n in sizes:
        flat.resize((n, n), Image.LANCZOS).save(OUT / f"app-{n}.png", optimize=True)
    flat.save(OUT / "app.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
    apple_grid().save(OUT / "app.icns")
    flat.resize((256, 256), Image.LANCZOS).save(WINDOW_ICON, optimize=True)
    flat.resize((64, 64), Image.LANCZOS).save(TRAY_ICON, optimize=True)
    for path in sorted(OUT.iterdir()):
        print(f"{path.relative_to(ROOT)}: {path.stat().st_size} bytes")
    for path in (WINDOW_ICON, TRAY_ICON):
        print(f"{path.relative_to(ROOT)}: {path.stat().st_size} bytes")


if __name__ == "__main__":
    main()

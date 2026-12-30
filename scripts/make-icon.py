#!/usr/bin/env python3
"""Draws ClawDive's app icon and writes it as app/Resources/ClawDive.icns.

Run it after changing the drawing; the result is kept in the repository,
so that building the app needs neither Python nor this script. It needs
Pillow.

The picture: a rounded square going from deep blue at the top, the water,
to near black below, with three claw marks coming down through it in the
orange of the frame ClawDive draws around the screen while it works.
"""

import os
import sys

from PIL import Image, ImageDraw, ImageFilter

SIZE = 1024
# Drawn larger and scaled down, for smooth edges.
OVER = 4
# The shape macOS gives app icons: a rounded square of 824 points in a
# canvas of 1024, with room around it for the shadow.
BODY = 824
RADIUS = 185

TOP = (24, 92, 140)
BOTTOM = (8, 16, 34)
CLAW = (255, 149, 0)
CLAW_TIP = (255, 204, 102)


def blend(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def draw():
    side = SIZE * OVER
    inset = (SIZE - BODY) // 2 * OVER
    body = (inset, inset, side - inset, side - inset)

    gradient = Image.new("RGB", (1, side))
    for y in range(side):
        gradient.putpixel((0, y), blend(TOP, BOTTOM, min(1.0, max(0.0, (y - inset) / (BODY * OVER)))))
    gradient = gradient.resize((side, side))

    mask = Image.new("L", (side, side), 0)
    ImageDraw.Draw(mask).rounded_rectangle(body, RADIUS * OVER, fill=255)

    # Three marks, each a stroke that is widest in the middle and comes to
    # a point at both ends, leaning the way a paw comes down.
    marks = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    pen = ImageDraw.Draw(marks)
    middle = side / 2
    for index, offset in enumerate((-150, 0, 150)):
        top = (middle + (offset + 105) * OVER, middle - (250 - abs(offset) * 0.25) * OVER)
        bottom = (middle + (offset - 105) * OVER, middle + (250 - abs(offset) * 0.25) * OVER)
        steps = 220
        for step in range(steps + 1):
            t = step / steps
            x = top[0] + (bottom[0] - top[0]) * t
            y = top[1] + (bottom[1] - top[1]) * t
            # A slight curve, and a width that swells and tapers.
            x += 26 * OVER * (4 * t * (1 - t))
            width = 54 * OVER * (4 * t * (1 - t)) ** 0.7 + 2 * OVER
            pen.ellipse((x - width / 2, y - width / 2, x + width / 2, y + width / 2), fill=blend(CLAW_TIP, CLAW, t) + (255,))

    glow = marks.filter(ImageFilter.GaussianBlur(14 * OVER))
    picture = gradient.convert("RGBA")
    picture.alpha_composite(Image.eval(glow, lambda value: value // 2))
    picture.alpha_composite(marks)

    # A soft shadow under the body, as other app icons have.
    shadow = Image.new("L", (side, side), 0)
    ImageDraw.Draw(shadow).rounded_rectangle(
        (body[0], body[1] + 10 * OVER, body[2], body[3] + 10 * OVER), RADIUS * OVER, fill=110
    )
    shadow = shadow.filter(ImageFilter.GaussianBlur(16 * OVER))

    icon = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    icon.putalpha(shadow)
    icon.paste(picture, (0, 0), mask)
    return icon.resize((SIZE, SIZE), Image.LANCZOS)


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    out = os.path.join(here, "..", "app", "Resources", "ClawDive.icns")
    icon = draw()
    if len(sys.argv) > 1:
        icon.save(sys.argv[1])
    icon.save(out, format="ICNS", sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)])
    print("wrote", os.path.normpath(out), os.path.getsize(out), "bytes")


if __name__ == "__main__":
    main()

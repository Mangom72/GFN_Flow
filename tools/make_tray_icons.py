"""Draw the notification-area icons: the GFN Flow mark without its background.

Two sets, picked at run time by the taskbar theme:
  assets/tray-on-dark.ico   lavender mark and mint arrow (the app colours) for a dark taskbar
  assets/tray-on-light.ico  deeper violet and green, which keep their contrast on a light taskbar

The mark is redrawn as vectors (in the 1254 px space of assets/gfn-flow.png) with bolder strokes
than the app icon, so it still reads at 16 px. Needs pycairo and Pillow.

    python tools/make_tray_icons.py
"""
import math
from pathlib import Path

import cairo
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SIZES = (16, 20, 24, 32, 40, 48, 64)
THEMES = {
    'tray-on-dark.ico': ('#B4A7F6', '#86C8AC'),
    'tray-on-light.ico': ('#6A52E0', '#17955F'),
}
BOX = (290, 285, 1000, 970)  # the mark's extent in the source space
STROKE, LINE, HOLE, ARROW = 180, 82, 50, 1.12


def rgb(colour):
    colour = colour.lstrip('#')
    return tuple(int(colour[i:i + 2], 16) / 255 for i in (0, 2, 4))


def draw(ctx, lavender, green):
    ctx.push_group()
    ctx.set_source_rgb(*rgb(lavender))
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    ctx.set_line_join(cairo.LINE_JOIN_ROUND)
    # Top stroke: a short stub on the left, a rounded corner, the bar to the right.
    ctx.set_line_width(STROKE)
    ctx.move_to(372, 450)
    ctx.arc(467, 455, 95, math.pi, 1.5 * math.pi)
    ctx.line_to(925, 360)
    ctx.stroke()
    # Middle stroke: down from the bar, left, then down the stem.
    width = STROKE * 0.93
    y = 555 + width / 2
    inner, outer = 70, 160 - width / 2
    ctx.set_line_width(width)
    ctx.move_to(727, 360)
    ctx.arc(727 - inner, y - inner, inner, 0, 0.5 * math.pi)
    ctx.arc_negative(365 + outer, y + outer, outer, 1.5 * math.pi, math.pi)
    ctx.line_to(365, 895)
    ctx.stroke()
    # The flow line into the arrow.
    ctx.set_line_width(LINE)
    ctx.set_line_cap(cairo.LINE_CAP_BUTT)
    ctx.move_to(436, 686)
    ctx.line_to(870, 686)
    ctx.stroke()
    # The two nodes are holes in the path.
    ctx.set_operator(cairo.OPERATOR_CLEAR)
    for x, y, radius in ((743, 407, HOLE), (436, 686, HOLE * 1.07)):
        ctx.arc(x, y, radius, 0, 2 * math.pi)
        ctx.fill()
    ctx.set_operator(cairo.OPERATOR_OVER)
    ctx.pop_group_to_source()
    ctx.paint()
    # The play arrow, with rounded corners.
    cx, cy = 900, 686
    points = [(cx + (x - cx) * ARROW, cy + (y - cy) * ARROW) for x, y in ((845, 595), (975, 686), (845, 777))]
    ctx.set_source_rgb(*rgb(green))
    ctx.set_line_width(36 * ARROW)
    ctx.move_to(*points[0])
    for point in points[1:]:
        ctx.line_to(*point)
    ctx.close_path()
    ctx.fill_preserve()
    ctx.stroke()


def render(size, lavender, green, pad=0.03):
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    ctx = cairo.Context(surface)
    x0, y0, x1, y1 = BOX
    scale = size * (1 - 2 * pad) / max(x1 - x0, y1 - y0)
    ctx.translate(size / 2, size / 2)
    ctx.scale(scale, scale)
    ctx.translate(-(x0 + x1) / 2, -(y0 + y1) / 2)
    draw(ctx, lavender, green)
    surface.flush()
    return Image.frombuffer('RGBA', (size, size), bytes(surface.get_data()), 'raw', 'BGRa', 0, 1).copy()


def main():
    for name, (lavender, green) in THEMES.items():
        images = [render(size, lavender, green) for size in SIZES]
        path = ROOT / 'assets' / name
        images[-1].save(path, sizes=[(s, s) for s in SIZES], append_images=images[:-1])
        print(path)


if __name__ == '__main__':
    main()

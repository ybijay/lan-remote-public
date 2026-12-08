"""Draws the lan-remote icon and writes the files the builds use:
lan-remote.png (1024 px), lan-remote.icns (macOS) and lan-remote.ico (Windows).

Run from the repo root: python3 assets/make-icons.py   (needs Pillow)
"""
from PIL import Image, ImageDraw, ImageFilter

S = 4096  # drawn large, then scaled down for smooth edges


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def gradient(w, h, top, bottom):
    g = Image.new("RGBA", (1, h))
    for y in range(h):
        g.putpixel((0, y), lerp(top, bottom, y / (h - 1)) + (255,))
    return g.resize((w, h))


def rounded_mask(size, box, radius):
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius=radius, fill=255)
    return m


def draw(mac):
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    # macOS icons sit on a 824/1024 tile with room for a shadow;
    # Windows icons use the whole square.
    pad = round(S * 100 / 1024) if mac else round(S * 24 / 1024)
    tile = (pad, pad, S - pad, S - pad)
    tw = tile[2] - tile[0]
    radius = round(tw * 0.225)
    if mac:
        shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        ImageDraw.Draw(shadow).rounded_rectangle(
            (tile[0], tile[1] + S // 80, tile[2], tile[3] + S // 80),
            radius=radius, fill=(0, 0, 0, 110))
        img.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(S // 60)))
    bg = gradient(S, S, (52, 132, 246), (26, 64, 170))
    img.paste(bg, (0, 0), rounded_mask((S, S), tile, radius))

    d = ImageDraw.Draw(img)
    u = tw / 100  # tile units

    def box(x0, y0, x1, y1):
        return (tile[0] + x0 * u, tile[1] + y0 * u, tile[0] + x1 * u, tile[1] + y1 * u)

    white = (255, 255, 255, 255)
    # Monitor: white bezel, screen, stand.
    d.rounded_rectangle(box(16, 22, 84, 68), radius=5 * u, fill=white)
    screen = box(21, 27, 79, 63)
    sw = int(screen[2] - screen[0])
    sh = int(screen[3] - screen[1])
    scr = gradient(sw, sh, (20, 40, 92), (36, 86, 190))
    img.paste(scr, (int(screen[0]), int(screen[1])),
              rounded_mask((sw, sh), (0, 0, sw - 1, sh - 1), int(2 * u)))
    d.polygon([(tile[0] + 44 * u, tile[1] + 68 * u), (tile[0] + 56 * u, tile[1] + 68 * u),
               (tile[0] + 58 * u, tile[1] + 77 * u), (tile[0] + 42 * u, tile[1] + 77 * u)],
              fill=(225, 234, 250, 255))
    d.rounded_rectangle(box(33, 76, 67, 81), radius=2.5 * u, fill=white)

    # Two arrows on the screen: one each way, "this computer <-> that one".
    teal = (94, 234, 212, 255)
    amber = (255, 196, 77, 255)
    t = 3.2 * u

    def arrow(x0, x1, y, colour):
        d.line([(tile[0] + x0 * u, tile[1] + y * u), (tile[0] + x1 * u, tile[1] + y * u)],
               fill=colour, width=round(t))
        sgn = 1 if x1 > x0 else -1
        tip = (tile[0] + (x1 + sgn * 3.5) * u, tile[1] + y * u)
        d.polygon([tip, (tile[0] + (x1 - sgn * 3) * u, tile[1] + (y - 6) * u),
                   (tile[0] + (x1 - sgn * 3) * u, tile[1] + (y + 6) * u)], fill=colour)

    arrow(31, 63, 38.5, teal)
    arrow(69, 37, 51.5, amber)
    return img


def main():
    mac = draw(True).resize((1024, 1024), Image.LANCZOS)
    win = draw(False)
    mac.save("assets/lan-remote.png")
    mac.save("assets/lan-remote.icns",
             sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)])
    win1k = win.resize((1024, 1024), Image.LANCZOS)
    win1k.save("assets/lan-remote.ico",
               sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (256, 256)])


if __name__ == "__main__":
    main()

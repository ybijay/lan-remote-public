"""Pre-renders the few lines the viewer shows over a locked Mac's screen
(it has no text renderer of its own). Writes crates/client/src/unlock_text.bin:
for each line, u16 width, u16 height (little-endian), then width*height
alpha bytes. Drawn at 2x; the viewer halves them on normal-density screens.

    python3 assets/make-unlock-text.py   (needs Pillow and DejaVu Sans)
"""
import struct
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

LINES = [
    "This Mac is locked: type its password, then press Return",
    "Unlocking the Mac...",
    "Wrong password. Type it again, then press Return",
    "Screen Sharing is off on that Mac, so it can't be unlocked from here",
    "Unlocking didn't work. Try again, or unlock it at the Mac",
]

font = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 30)
out = bytearray()
for text in LINES:
    left, top, right, bottom = font.getbbox(text)
    w, h = right - left + 2, 40
    img = Image.new("L", (w, h), 0)
    ImageDraw.Draw(img).text((1 - left, 4), text, font=font, fill=255)
    out += struct.pack("<HH", w, h) + img.tobytes()
root = Path(__file__).resolve().parent.parent
(root / "crates/client/src/unlock_text.bin").write_bytes(bytes(out))
print(len(out), "bytes")

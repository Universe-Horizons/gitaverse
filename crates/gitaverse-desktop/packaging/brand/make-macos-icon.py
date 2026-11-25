"""Make gitaverse-icon-macos-1024.png: the logo on a black macOS-grid squircle.

The source PNG has a glowing logo on a transparent background, which looks
transparent in the Dock. This puts it on a black rounded square (824x824,
centred, radius 185, per Apple's icon grid) with transparent outside.
Run from anywhere: python3 make-macos-icon.py
"""
from pathlib import Path
from PIL import Image, ImageDraw

here = Path(__file__).parent
S, SQ, R, SS = 1024, 824, 185, 4
logo = Image.open(here / "gitaverse-icon-1024.png").convert("RGBA")
logo = logo.crop(logo.getbbox())

mask = Image.new("L", (S * SS, S * SS), 0)
o = (S - SQ) // 2 * SS
ImageDraw.Draw(mask).rounded_rectangle([o, o, o + SQ * SS - 1, o + SQ * SS - 1], R * SS, fill=255)
mask = mask.resize((S, S), Image.LANCZOS)

target = int(SQ * 0.74)
scale = target / max(logo.size)
logo = logo.resize((round(logo.width * scale), round(logo.height * scale)), Image.LANCZOS)
base = Image.new("RGBA", (S, S), (0, 0, 0, 255))
base.alpha_composite(logo, ((S - logo.width) // 2, (S - logo.height) // 2))
base.putalpha(mask)
base.save(here / "gitaverse-icon-macos-1024.png")

"""Generate the desktop icon set without external assets."""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter


ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "icons"
OUT.mkdir(exist_ok=True)
SIZE = 512


def rounded_gradient() -> Image.Image:
    image = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    bg = Image.new("RGBA", (SIZE, SIZE), "#102b2b")
    px = bg.load()
    for y in range(SIZE):
        for x in range(SIZE):
            t = (x + y) / (2 * SIZE)
            r = int(12 + 10 * t)
            g = int(37 + 35 * t)
            b = int(38 + 25 * t)
            px[x, y] = (r, g, b, 255)
    mask = Image.new("L", (SIZE, SIZE), 0)
    ImageDraw.Draw(mask).rounded_rectangle((16, 16, SIZE - 16, SIZE - 16), radius=112, fill=255)
    image.paste(bg, (0, 0), mask)
    return image


def make_icon() -> Image.Image:
    image = rounded_gradient()
    glow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((70, 90, 442, 462), fill=(255, 164, 76, 46))
    glow = glow.filter(ImageFilter.GaussianBlur(66))
    image = Image.alpha_composite(image, glow)
    d = ImageDraw.Draw(image)

    # Warm waveform emblem: three equalizer pillars inside a bright ring.
    center = (256, 276)
    d.ellipse((116, 136, 396, 416), outline=(246, 241, 228, 235), width=28)
    bars = [(-78, 56, 112), (-26, 112, 168), (26, 78, 134), (78, 44, 100)]
    for dx, hh, halfwidth in bars:
        x0 = center[0] + dx - 14
        x1 = center[0] + dx + 14
        d.rounded_rectangle((x0, center[1] - hh, x1, center[1] + hh), radius=14, fill=(255, 181, 83, 255))

    # A small mint signal dot and curved halo.
    d.ellipse((348, 92, 414, 158), fill=(121, 231, 199, 255))
    d.arc((240, 36, 480, 250), start=252, end=346, fill=(121, 231, 199, 210), width=18)
    return image


if __name__ == "__main__":
    icon = make_icon()
    icon.save(OUT / "icon.png")
    for name, size in {
        "32x32.png": 32,
        "128x128.png": 128,
        "128x128@2x.png": 256,
        "icon.ico": 256,
    }.items():
        resized = icon.resize((size, size), Image.Resampling.LANCZOS)
        if name.endswith(".ico"):
            resized.save(
                OUT / name,
                format="ICO",
                sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
            )
        else:
            resized.save(OUT / name)
    print(f"icons written to {OUT}")

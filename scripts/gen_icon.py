"""Render the ShareDesk logo (same shapes as crates/app/ui/icons/logo.svg)
into crates/app/assets/sharedesk.ico and sharedesk.png.

Usage: python scripts/gen_icon.py
"""
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "app" / "assets"
INK, PAPER, PINK, YELLOW = (0, 0, 0, 255), (255, 255, 255, 255), (255, 144, 232, 255), (255, 201, 0, 255)


def render(size: int) -> Image.Image:
    s = size / 48.0
    ss = 4  # supersample for smooth edges
    img = Image.new("RGBA", (size * ss, size * ss), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    k = s * ss
    w = max(1, round(1.5 * k)) if size >= 32 else max(1, round(2.0 * k))

    def rect(x, y, rw, rh, fill):
        d.rounded_rectangle([x * k, y * k, (x + rw) * k, (y + rh) * k], radius=2 * k, fill=fill, outline=INK, width=w)

    rect(3, 9, 24, 17, PINK)
    rect(21, 19, 24, 17, YELLOW)
    cursor = [(27, 26), (27, 41), (31, 37), (34, 44), (37, 42.5), (34, 36), (39.5, 36)]
    d.polygon([(x * k, y * k) for x, y in cursor], fill=PAPER, outline=INK, width=w)
    return img.resize((size, size), Image.LANCZOS)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    big = render(256)
    big.save(OUT / "sharedesk.png")
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [render(n) for n in sizes]
    frames[-1].save(OUT / "sharedesk.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    print("wrote", OUT / "sharedesk.ico")


if __name__ == "__main__":
    main()

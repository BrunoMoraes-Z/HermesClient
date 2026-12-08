"""Regenerates assets/branding/hermes.ico (Windows app/installer icon) from the PNG logos.

Usage: python scripts/make-icon.py   (requires Pillow; run from any directory)

The .ico is committed, so this only needs to run when the logo changes.
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
BRANDING = ROOT / "assets" / "branding"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def main() -> None:
    big = Image.open(BRANDING / "logo-256.png").convert("RGBA")
    out = BRANDING / "hermes.ico"
    big.save(out, format="ICO", sizes=[(s, s) for s in SIZES])
    print(f"wrote {out} ({', '.join(str(s) for s in SIZES)} px)")


if __name__ == "__main__":
    main()

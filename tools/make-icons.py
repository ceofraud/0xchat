#!/usr/bin/env python3
"""Generate 0xchat's icon assets from the source logo artwork.

Reads `app-image2.jpg` (the flat, white-background logo artwork) and produces:

  * assets/icon.png        - tight, transparent, full-bleed master. Drives the
                              Windows .ico, the eframe window icon, and the
                              in-app 64px logo (all via `include_bytes!`).
  * assets/icon-macos.png  - the same logo composited onto a white rounded-rect
                              tile sized to Apple's Human Interface Guidelines
                              icon grid (824x824 content inset in a 1024x1024
                              canvas, corner radius 824*0.225). Used only by
                              deploy.sh to build icon.icns.
  * assets/icon.ico        - multi-size (16..256) ICO built from icon.png,
                              replacing the old single-16x16-entry file.

Requires Pillow, numpy and scipy (not part of the crate's runtime deps - this
is an offline asset-generation tool, not something CI or deploy.sh runs).

Usage:
    python3 tools/make-icons.py
"""

from __future__ import annotations

import pathlib

import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy import ndimage

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "app-image2.jpg"
ASSETS = ROOT / "assets"

CANVAS = 1024
# Windows/in-app master: full-bleed with a small safety margin.
FULLBLEED_MARGIN = 0.02  # 2% on each side -> art fills ~98% of the canvas
# macOS HIG grid: content occupies 824/1024 of the canvas.
MACOS_TILE = 824
MACOS_TILE_RADIUS = round(MACOS_TILE * 0.225)
MACOS_TILE_INSET = (CANVAS - MACOS_TILE) // 2  # 100px
# Logo fills this fraction of the tile's width inside the white square.
MACOS_LOGO_FRACTION = 0.78

ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]


def extract_logo(source_path: pathlib.Path) -> Image.Image:
    """Remove the connected white background and return a tightly cropped,
    transparent RGBA image of just the logo.

    A flat "white -> transparent" key would also punch a hole through the
    speech bubble's white interior, so background removal is done as a
    flood fill from the image border: only white connected to the border is
    treated as background, everything else (including the bubble's interior
    white) stays opaque.
    """
    img = Image.open(source_path).convert("RGB")
    arr = np.asarray(img)

    # Candidate "near white" pixels (JPEG noise means background isn't a flat 255).
    near_white = arr.min(axis=2) > 235

    # Connected-component label the candidate mask, then keep only components
    # that touch the image border - that is the actual background region.
    labels, _ = ndimage.label(near_white, structure=np.ones((3, 3)))
    border_labels = set(labels[0, :]) | set(labels[-1, :]) | set(labels[:, 0]) | set(labels[:, -1])
    border_labels.discard(0)
    background = np.isin(labels, list(border_labels))

    alpha = np.where(background, 0, 255).astype(np.uint8)
    alpha_img = Image.fromarray(alpha, mode="L")
    # Feather the cutout edge to remove JPEG ringing; a hard binary mask
    # leaves a visible grey/white halo around the gear teeth. This only
    # softens pixels near the boundary - deep interior/exterior are already
    # uniform 255/0 and pass through the blur unchanged.
    alpha_img = alpha_img.filter(ImageFilter.GaussianBlur(radius=1.0))

    rgba = img.convert("RGBA")
    rgba.putalpha(alpha_img)

    bbox = alpha_img.getbbox()
    if bbox is None:
        raise RuntimeError("background removal produced an empty image - check the threshold")
    # A couple of pixels of padding so the feathered edge isn't clipped.
    pad = 2
    l, t, r, b = bbox
    l, t = max(l - pad, 0), max(t - pad, 0)
    r, b = min(r + pad, rgba.width), min(b + pad, rgba.height)
    cropped = rgba.crop((l, t, r, b))
    print(f"Extracted logo: {cropped.width}x{cropped.height} (from {img.width}x{img.height} source)")
    return cropped


def fit_centered(logo: Image.Image, box: int) -> Image.Image:
    """Return a `box`x`box` transparent canvas with `logo` scaled (preserving
    aspect ratio) to fit inside it, centered."""
    scale = min(box / logo.width, box / logo.height)
    new_size = (max(1, round(logo.width * scale)), max(1, round(logo.height * scale)))
    resized = logo.resize(new_size, Image.LANCZOS)
    canvas = Image.new("RGBA", (box, box), (0, 0, 0, 0))
    offset = ((box - resized.width) // 2, (box - resized.height) // 2)
    canvas.paste(resized, offset, resized)
    return canvas


def make_fullbleed(logo: Image.Image) -> Image.Image:
    box = round(CANVAS * (1 - 2 * FULLBLEED_MARGIN))
    fitted = fit_centered(logo, box)
    canvas = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    offset = ((CANVAS - box) // 2, (CANVAS - box) // 2)
    canvas.paste(fitted, offset, fitted)
    return canvas


def rounded_rect_mask(size: int, radius: int) -> Image.Image:
    # Supersample for a smooth, anti-aliased corner.
    scale = 4
    big = Image.new("L", (size * scale, size * scale), 0)
    draw = ImageDraw.Draw(big)
    draw.rounded_rectangle((0, 0, size * scale - 1, size * scale - 1), radius=radius * scale, fill=255)
    return big.resize((size, size), Image.LANCZOS)


def make_macos(logo: Image.Image) -> Image.Image:
    canvas = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))

    # Soft drop shadow, offset below the tile.
    shadow_mask = rounded_rect_mask(MACOS_TILE, MACOS_TILE_RADIUS)
    shadow = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    shadow_layer = Image.new("RGBA", (MACOS_TILE, MACOS_TILE), (0, 0, 0, 90))
    shadow_layer.putalpha(shadow_mask.point(lambda v: v * 90 // 255))
    shadow.paste(shadow_layer, (MACOS_TILE_INSET, MACOS_TILE_INSET + 14), shadow_layer)
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=18))
    canvas = Image.alpha_composite(canvas, shadow)

    # White rounded-rect tile.
    tile_mask = rounded_rect_mask(MACOS_TILE, MACOS_TILE_RADIUS)
    tile = Image.new("RGBA", (MACOS_TILE, MACOS_TILE), (255, 255, 255, 255))
    tile.putalpha(tile_mask)
    tile_layer = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    tile_layer.paste(tile, (MACOS_TILE_INSET, MACOS_TILE_INSET), tile)
    canvas = Image.alpha_composite(canvas, tile_layer)

    # Logo, centered within the tile.
    logo_box = round(MACOS_TILE * MACOS_LOGO_FRACTION)
    fitted_logo = fit_centered(logo, logo_box)
    logo_layer = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    offset = ((CANVAS - logo_box) // 2, (CANVAS - logo_box) // 2)
    logo_layer.paste(fitted_logo, offset, fitted_logo)
    canvas = Image.alpha_composite(canvas, logo_layer)

    return canvas


def make_ico(fullbleed: Image.Image, out_path: pathlib.Path) -> None:
    # Resize explicitly per size with LANCZOS so small sizes stay legible,
    # rather than relying on Pillow's internal ICO resizing.
    frames = [fullbleed.resize((s, s), Image.LANCZOS) for s in ICO_SIZES]
    largest = frames[-1]
    largest.save(out_path, format="ICO", sizes=[(s, s) for s in ICO_SIZES])
    print(f"Wrote {out_path} ({', '.join(f'{s}x{s}' for s in ICO_SIZES)})")


def main() -> None:
    logo = extract_logo(SOURCE)

    fullbleed = make_fullbleed(logo)
    fullbleed_path = ASSETS / "icon.png"
    fullbleed.save(fullbleed_path)
    print(f"Wrote {fullbleed_path} ({fullbleed.width}x{fullbleed.height})")

    macos = make_macos(logo)
    macos_path = ASSETS / "icon-macos.png"
    macos.save(macos_path)
    print(f"Wrote {macos_path} ({macos.width}x{macos.height})")

    make_ico(fullbleed, ASSETS / "icon.ico")


if __name__ == "__main__":
    main()

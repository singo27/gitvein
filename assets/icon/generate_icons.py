#!/usr/bin/env python3
"""
GitVein Icon Series Generator

Generates the complete, reproducible cross-platform icon suite for GitVein:
  - Canonical SVG masters:
      * assets/icon/GitVein.svg          (Cross-platform app icon, tight-margin superellipse)
      * assets/icon/GitVein-macos.svg    (macOS HIG squircle with calibrated inset & shadow)
      * assets/icon/GitVein-small.svg    (Optical small-size master for 16/24/32px)
      * assets/icon/GitVein-mark.svg     (Transparent full-color brand mark)
      * assets/icon/GitVein-mono.svg     (Monochrome currentColor template mark)
  - Raster PNG series:
      * assets/icon/GitVein-1024.png     (1024x1024 standard high-res app icon)
      * assets/icon/png/{16,24,32,48,64,128,256,512}x*.png
  - Native OS bundles:
      * assets/icon/GitVein.icns         (macOS multi-resolution ICNS, 16..1024 @1x/@2x)
      * assets/icon/GitVein.ico          (Windows multi-resolution ICO, 16..256)

Usage:
  python3 assets/icon/generate_icons.py [--preview /path/to/contact-sheet.png]
"""

from __future__ import annotations

import argparse
import io
import math
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent
PNG_DIR = ROOT / "png"


# ---------------------------------------------------------------------------
# Geometry helpers: True continuous Apple-style superellipse (squircle)
# ---------------------------------------------------------------------------

def superellipse_path(cx: float, cy: float, half: float, n: float = 4.6, samples: int = 160) -> str:
    """Return a smooth closed SVG path approximating |x/half|^n + |y/half|^n = 1."""
    pts: list[tuple[float, float]] = []
    for i in range(samples):
        theta = (2.0 * math.pi * i) / samples
        ct = math.cos(theta)
        st = math.sin(theta)
        x = cx + half * math.copysign(abs(ct) ** (2.0 / n), ct)
        y = cy + half * math.copysign(abs(st) ** (2.0 / n), st)
        pts.append((x, y))
    parts = [f"M {pts[0][0]:.2f} {pts[0][1]:.2f}"]
    parts.extend(f"L {x:.2f} {y:.2f}" for x, y in pts[1:])
    parts.append("Z")
    return " ".join(parts)


# ---------------------------------------------------------------------------
# Canonical SVG builders
# ---------------------------------------------------------------------------

def _glyph_defs(prefix: str) -> str:
    """Shared linear gradients and subtle glow filters for the GitVein graph veins."""
    return f"""
    <!-- Vein conduit gradients -->
    <linearGradient id="{prefix}-blue" x1="374" y1="752" x2="374" y2="262" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#3a7ff5"/>
      <stop offset="52%" stop-color="#5b9cf6"/>
      <stop offset="100%" stop-color="#8cc4ff"/>
    </linearGradient>
    <linearGradient id="{prefix}-green" x1="374" y1="742" x2="554" y2="274" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#2ba36f"/>
      <stop offset="50%" stop-color="#4cc38a"/>
      <stop offset="100%" stop-color="#7ae6b5"/>
    </linearGradient>
    <linearGradient id="{prefix}-violet" x1="554" y1="512" x2="698" y2="338" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#8a5bf5"/>
      <stop offset="55%" stop-color="#b084f5"/>
      <stop offset="100%" stop-color="#d6bcff"/>
    </linearGradient>
    <linearGradient id="{prefix}-head-ring" x1="374" y1="220" x2="374" y2="328" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#c2e2ff"/>
      <stop offset="48%" stop-color="#6db0ff"/>
      <stop offset="100%" stop-color="#468af2"/>
    </linearGradient>
    <radialGradient id="{prefix}-head-halo" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="#7ec0ff" stop-opacity="0.48"/>
      <stop offset="55%" stop-color="#5b9cf6" stop-opacity="0.16"/>
      <stop offset="100%" stop-color="#5b9cf6" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="{prefix}-blue-ring" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#8ac2ff"/>
      <stop offset="100%" stop-color="#4b8df5"/>
    </linearGradient>
    <linearGradient id="{prefix}-green-ring" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#7be8b6"/>
      <stop offset="100%" stop-color="#36ae78"/>
    </linearGradient>
    <linearGradient id="{prefix}-violet-ring" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#d9c0ff"/>
      <stop offset="100%" stop-color="#9665ef"/>
    </linearGradient>
    <radialGradient id="{prefix}-head-core" cx="45%" cy="38%" r="60%">
      <stop offset="0%" stop-color="#ffffff"/>
      <stop offset="70%" stop-color="#e8f2ff"/>
      <stop offset="100%" stop-color="#c6dfff"/>
    </radialGradient>

    <!-- Soft recessed elevation shadow under veins -->
    <filter id="{prefix}-vein-shadow" x="-25%" y="-25%" width="150%" height="150%">
      <feDropShadow dx="0" dy="10" stdDeviation="11" flood-color="#05070c" flood-opacity="0.58"/>
    </filter>
    <!-- Soft colored vein bloom -->
    <filter id="{prefix}-glow-blue" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="14" result="b"/>
      <feColorMatrix in="b" type="matrix"
        values="0 0 0 0 0.357
                0 0 0 0 0.612
                0 0 0 0 0.965
                0 0 0 0.42 0"/>
    </filter>
    <filter id="{prefix}-glow-green" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="13" result="b"/>
      <feColorMatrix in="b" type="matrix"
        values="0 0 0 0 0.298
                0 0 0 0 0.765
                0 0 0 0 0.541
                0 0 0 0.36 0"/>
    </filter>
    <filter id="{prefix}-glow-violet" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="13" result="b"/>
      <feColorMatrix in="b" type="matrix"
        values="0 0 0 0 0.690
                0 0 0 0 0.518
                0 0 0 0 0.961
                0 0 0 0.38 0"/>
    </filter>
"""


def _glyph_markup(prefix: str, transform: str = "", include_glow: bool = True) -> str:
    """
    Core GitVein 3-lane commit graph glyph in 1024x1024 reference coordinates.
    Optical center is tuned to (512, 506) inside an 824x824 squircle.
    Every branch departs and arrives with pure vertical tangents at commit node centers.
    """
    # Key node coordinates (optically balanced by visual mass)
    mx = 374
    ex = 554
    vx = 698

    y_top = 274
    y_mid = 512
    y_bot = 744
    y_vtip = 342

    # Smooth G2-like cubic S-curves with vertical tangents at every node
    d_main = f"M {mx} {y_bot} L {mx} {y_top}"
    d_emerald_low = f"M {mx} {y_bot} C {mx} 636, {ex} 624, {ex} {y_mid}"
    d_emerald_high = f"M {ex} {y_mid} C {ex} 398, {mx} 386, {mx} {y_top}"
    d_violet = f"M {ex} {y_mid} C {ex} 426, {vx} 430, {vx} {y_vtip}"

    glow_layer = ""
    if include_glow:
        glow_layer = f"""
      <!-- Subtle luminous vein aura -->
      <g fill="none" stroke-linecap="round" stroke-linejoin="round">
        <path d="{d_main}" stroke="#5b9cf6" stroke-width="46" filter="url(#{prefix}-glow-blue)"/>
        <path d="{d_emerald_low} {d_emerald_high}" stroke="#4cc38a" stroke-width="40" filter="url(#{prefix}-glow-green)"/>
        <path d="{d_violet}" stroke="#b084f5" stroke-width="38" filter="url(#{prefix}-glow-violet)"/>
      </g>
      <circle cx="{mx}" cy="{y_top}" r="96" fill="url(#{prefix}-head-halo)"/>"""

    return f"""
    <g {f'transform="{transform}"' if transform else ''}>
      {glow_layer}

      <!-- Layered vein conduits with recessed drop shadow -->
      <g fill="none" stroke-linecap="round" stroke-linejoin="round" filter="url(#{prefix}-vein-shadow)">
        <!-- Emerald merge loop -->
        <path d="{d_emerald_low}" stroke="url(#{prefix}-green)" stroke-width="38"/>
        <path d="{d_emerald_high}" stroke="url(#{prefix}-green)" stroke-width="38"/>
        <!-- Violet feature vein -->
        <path d="{d_violet}" stroke="url(#{prefix}-violet)" stroke-width="36"/>
        <!-- Main sapphire trunk -->
        <path d="{d_main}" stroke="url(#{prefix}-blue)" stroke-width="44"/>
      </g>

      <!-- Delicate luminous inner filament highlight ("vein core") -->
      <g fill="none" stroke-linecap="round" stroke-linejoin="round" opacity="0.25">
        <path d="{d_emerald_low}" stroke="#d8ffec" stroke-width="5.5"/>
        <path d="{d_emerald_high}" stroke="#d8ffec" stroke-width="5.5"/>
        <path d="{d_violet}" stroke="#f3e8ff" stroke-width="5.0"/>
        <path d="{d_main}" stroke="#e2f0ff" stroke-width="6.5"/>
      </g>

      <!-- Commit nodes (subtle separation halo + luminous gradient ring + deep obsidian core) -->
      <g filter="url(#{prefix}-vein-shadow)">
        <!-- Bottom root commit (main) -->
        <circle cx="{mx}" cy="{y_bot}" r="48.5" fill="#0d1018" opacity="0.56"/>
        <circle cx="{mx}" cy="{y_bot}" r="43" fill="url(#{prefix}-blue-ring)"/>
        <circle cx="{mx}" cy="{y_bot}" r="21" fill="#131722"/>

        <!-- Mid commit (main) -->
        <circle cx="{mx}" cy="{y_mid}" r="48.5" fill="#0d1018" opacity="0.56"/>
        <circle cx="{mx}" cy="{y_mid}" r="43" fill="url(#{prefix}-blue-ring)"/>
        <circle cx="{mx}" cy="{y_mid}" r="21" fill="#131722"/>

        <!-- Mid branch fork commit (emerald; cleanly anchors emerald + violet junction) -->
        <circle cx="{ex}" cy="{y_mid}" r="47.5" fill="#0d1018" opacity="0.56"/>
        <circle cx="{ex}" cy="{y_mid}" r="42" fill="url(#{prefix}-green-ring)"/>
        <circle cx="{ex}" cy="{y_mid}" r="20.5" fill="#131722"/>

        <!-- Feature tip commit (violet) -->
        <circle cx="{vx}" cy="{y_vtip}" r="46.5" fill="#0d1018" opacity="0.56"/>
        <circle cx="{vx}" cy="{y_vtip}" r="41" fill="url(#{prefix}-violet-ring)"/>
        <circle cx="{vx}" cy="{y_vtip}" r="19.5" fill="#161425"/>

        <!-- Active HEAD merge commit (main top - radiant ice-white core) -->
        <circle cx="{mx}" cy="{y_top}" r="58" fill="#0d1018" opacity="0.50"/>
        <circle cx="{mx}" cy="{y_top}" r="52" fill="url(#{prefix}-head-ring)"/>
        <circle cx="{mx}" cy="{y_top}" r="26" fill="url(#{prefix}-head-core)"/>
      </g>
    </g>"""


def build_tile_svg(
    *,
    prefix: str,
    tile_half: float,
    squircle_n: float,
    shadow_dy: float,
    shadow_blur: float,
    shadow_opacity: float,
    glyph_scale: float,
) -> str:
    """Build a full-color GitVein app icon SVG on a continuous obsidian superellipse tile."""
    squircle_d = superellipse_path(512.0, 512.0, tile_half, n=squircle_n)
    rim_d = superellipse_path(512.0, 512.0, tile_half - 2.5, n=squircle_n)
    x0 = 512.0 - tile_half
    x1 = 512.0 + tile_half

    if abs(glyph_scale - 1.0) > 1e-4:
        transform = f"translate(512 512) scale({glyph_scale:.4f}) translate(-512 -512)"
    else:
        transform = ""

    return f"""<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024" fill="none">
  <defs>
    <clipPath id="{prefix}-clip">
      <path d="{squircle_d}"/>
    </clipPath>

    <!-- Obsidian slate tile gradient -->
    <linearGradient id="{prefix}-bg" x1="{x0:.1f}" y1="{x0:.1f}" x2="{x1:.1f}" y2="{x1:.1f}" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#262e42"/>
      <stop offset="46%" stop-color="#171c27"/>
      <stop offset="100%" stop-color="#0d1018"/>
    </linearGradient>

    <!-- Ambient multi-vein internal lighting -->
    <radialGradient id="{prefix}-ambient-blue" cx="35%" cy="30%" r="55%">
      <stop offset="0%" stop-color="#5b9cf6" stop-opacity="0.22"/>
      <stop offset="60%" stop-color="#5b9cf6" stop-opacity="0.05"/>
      <stop offset="100%" stop-color="#5b9cf6" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="{prefix}-ambient-green" cx="56%" cy="54%" r="44%">
      <stop offset="0%" stop-color="#4cc38a" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="#4cc38a" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="{prefix}-ambient-violet" cx="72%" cy="32%" r="36%">
      <stop offset="0%" stop-color="#b084f5" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="#b084f5" stop-opacity="0"/>
    </radialGradient>

    <!-- Glass-bevel specular rim highlight -->
    <linearGradient id="{prefix}-rim" x1="512" y1="{x0:.1f}" x2="512" y2="{x1:.1f}" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#ffffff" stop-opacity="0.28"/>
      <stop offset="28%" stop-color="#a8c7ff" stop-opacity="0.11"/>
      <stop offset="75%" stop-color="#ffffff" stop-opacity="0.03"/>
      <stop offset="100%" stop-color="#ffffff" stop-opacity="0.09"/>
    </linearGradient>

    <!-- Calibrated tile drop shadow -->
    <filter id="{prefix}-tile-shadow" x="-18%" y="-18%" width="136%" height="142%">
      <feDropShadow dx="0" dy="{shadow_dy:.1f}" stdDeviation="{shadow_blur:.1f}" flood-color="#000000" flood-opacity="{shadow_opacity:.2f}"/>
    </filter>
{_glyph_defs(prefix)}
  </defs>

  <!-- Outer elevation shadow -->
  <path d="{squircle_d}" fill="#12151e" filter="url(#{prefix}-tile-shadow)"/>

  <!-- Clipped tile interior -->
  <g clip-path="url(#{prefix}-clip)">
    <rect x="{x0:.1f}" y="{x0:.1f}" width="{tile_half * 2:.1f}" height="{tile_half * 2:.1f}" fill="url(#{prefix}-bg)"/>
    <rect x="{x0:.1f}" y="{x0:.1f}" width="{tile_half * 2:.1f}" height="{tile_half * 2:.1f}" fill="url(#{prefix}-ambient-blue)"/>
    <rect x="{x0:.1f}" y="{x0:.1f}" width="{tile_half * 2:.1f}" height="{tile_half * 2:.1f}" fill="url(#{prefix}-ambient-green)"/>
    <rect x="{x0:.1f}" y="{x0:.1f}" width="{tile_half * 2:.1f}" height="{tile_half * 2:.1f}" fill="url(#{prefix}-ambient-violet)"/>
{_glyph_markup(prefix, transform=transform, include_glow=True)}

    <!-- Crisp bevel rim -->
    <path d="{rim_d}" stroke="url(#{prefix}-rim)" stroke-width="5" fill="none"/>
  </g>
</svg>
"""


def build_small_svg() -> str:
    """
    Optical small-size SVG master tailored for 16x16, 24x24, and 32x32 icons.
    Uses tighter padding, bolder high-contrast strokes, larger nodes, and no blurry glow wash.
    """
    squircle_d = superellipse_path(512.0, 512.0, 468.0, n=4.9)
    rim_d = superellipse_path(512.0, 512.0, 460.0, n=4.9)

    mx = 338
    ex = 560
    vx = 732

    y_top = 236
    y_mid = 512
    y_bot = 788
    y_vtip = 314

    d_main = f"M {mx} {y_bot} L {mx} {y_top}"
    d_emerald_low = f"M {mx} {y_bot} C {mx} 652, {ex} 642, {ex} {y_mid}"
    d_emerald_high = f"M {ex} {y_mid} C {ex} 376, {mx} 368, {mx} {y_top}"
    d_violet = f"M {ex} {y_mid} C {ex} 410, {vx} 416, {vx} {y_vtip}"

    return f"""<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024" fill="none">
  <defs>
    <clipPath id="sm-clip">
      <path d="{squircle_d}"/>
    </clipPath>
    <linearGradient id="sm-bg" x1="32" y1="32" x2="992" y2="992" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#273046"/>
      <stop offset="50%" stop-color="#171c28"/>
      <stop offset="100%" stop-color="#0e111a"/>
    </linearGradient>
    <linearGradient id="sm-rim" x1="512" y1="32" x2="512" y2="992" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#ffffff" stop-opacity="0.34"/>
      <stop offset="100%" stop-color="#ffffff" stop-opacity="0.08"/>
    </linearGradient>
  </defs>

  <g clip-path="url(#sm-clip)">
    <rect x="32" y="32" width="960" height="960" fill="url(#sm-bg)"/>

    <!-- Bolder optical strokes for small pixel grids -->
    <g fill="none" stroke-linecap="round" stroke-linejoin="round">
      <path d="{d_emerald_low}" stroke="#4fd195" stroke-width="68"/>
      <path d="{d_emerald_high}" stroke="#4fd195" stroke-width="68"/>
      <path d="{d_violet}" stroke="#bd93ff" stroke-width="64"/>
      <path d="{d_main}" stroke="#66a6ff" stroke-width="76"/>
    </g>

    <!-- High-contrast enlarged commit nodes -->
    <circle cx="{mx}" cy="{y_bot}" r="70" fill="#66a6ff"/>
    <circle cx="{mx}" cy="{y_bot}" r="28" fill="#121621"/>

    <circle cx="{mx}" cy="{y_mid}" r="66" fill="#66a6ff"/>
    <circle cx="{mx}" cy="{y_mid}" r="26" fill="#121621"/>

    <circle cx="{ex}" cy="{y_mid}" r="68" fill="#4fd195"/>
    <circle cx="{ex}" cy="{y_mid}" r="26" fill="#121621"/>

    <circle cx="{vx}" cy="{y_vtip}" r="66" fill="#bd93ff"/>
    <circle cx="{vx}" cy="{y_vtip}" r="26" fill="#141324"/>

    <!-- Prominent bright HEAD commit -->
    <circle cx="{mx}" cy="{y_top}" r="82" fill="#85bcff"/>
    <circle cx="{mx}" cy="{y_top}" r="42" fill="#ffffff"/>

    <path d="{rim_d}" stroke="url(#sm-rim)" stroke-width="14" fill="none"/>
  </g>
</svg>
"""


def build_mark_svg() -> str:
    """Full-color transparent GitVein brand mark (no tile background, tight viewBox)."""
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="248 184 560 656" fill="none">
  <defs>
{_glyph_defs("mk")}
  </defs>
{_glyph_markup("mk", include_glow=False)}
</svg>
"""


def build_mono_svg() -> str:
    """
    Pure monochrome currentColor template mark (ideal for macOS menu bar,
    GPUI monochrome svg(), badges, and adaptive light/dark UI).
    Uses even-odd / mask cutouts so hollow commit cores are genuinely transparent.
    """
    mx = 374
    ex = 554
    vx = 698
    y_top = 274
    y_mid = 512
    y_bot = 744
    y_vtip = 342

    d_main = f"M {mx} {y_bot} L {mx} {y_top}"
    d_emerald_low = f"M {mx} {y_bot} C {mx} 636, {ex} 624, {ex} {y_mid}"
    d_emerald_high = f"M {ex} {y_mid} C {ex} 398, {mx} 386, {mx} {y_top}"
    d_violet = f"M {ex} {y_mid} C {ex} 426, {vx} 430, {vx} {y_vtip}"

    return f"""<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="232 176 592 672" fill="none">
  <defs>
    <mask id="mono-cutouts">
      <rect x="200" y="160" width="624" height="704" fill="#ffffff"/>
      <circle cx="{mx}" cy="{y_bot}" r="22" fill="#000000"/>
      <circle cx="{mx}" cy="{y_mid}" r="22" fill="#000000"/>
      <circle cx="{ex}" cy="{y_mid}" r="22" fill="#000000"/>
      <circle cx="{vx}" cy="{y_vtip}" r="21" fill="#000000"/>
    </mask>
  </defs>
  <g mask="url(#mono-cutouts)">
    <g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
      <path d="{d_main}" stroke-width="48"/>
      <path d="{d_emerald_low}" stroke-width="42"/>
      <path d="{d_emerald_high}" stroke-width="42"/>
      <path d="{d_violet}" stroke-width="40"/>
    </g>
    <g fill="currentColor">
      <circle cx="{mx}" cy="{y_bot}" r="48"/>
      <circle cx="{mx}" cy="{y_mid}" r="48"/>
      <circle cx="{ex}" cy="{y_mid}" r="47"/>
      <circle cx="{vx}" cy="{y_vtip}" r="45"/>
      <circle cx="{mx}" cy="{y_top}" r="56"/>
    </g>
  </g>
</svg>
"""


# ---------------------------------------------------------------------------
# SVG rasterization backend (auto-detects Chrome/Chromium, resvg, rsvg-convert)
# ---------------------------------------------------------------------------

def detect_rasterizer() -> tuple[str, str]:
    for tool in ("google-chrome", "chromium", "chromium-browser"):
        path = shutil.which(tool)
        if path:
            return ("chrome", path)
    for tool in ("resvg", "rsvg-convert"):
        path = shutil.which(tool)
        if path:
            return (tool, path)
    raise RuntimeError(
        "No SVG rasterizer found (tried google-chrome, chromium, resvg, rsvg-convert)."
    )


def rasterize_svg(svg_path: Path, size: int, backend: tuple[str, str]) -> Image.Image:
    """Rasterize an SVG file to a transparent RGBA Pillow Image at `size x size`."""
    kind, exe = backend
    with tempfile.TemporaryDirectory() as tmpdir:
        tmp = Path(tmpdir)
        out_png = tmp / "out.png"
        if kind == "chrome":
            # Render at 2x for supersampled crispness when size <= 512, or 1x for 1024
            render_px = size * 2 if size <= 512 else size
            html_path = tmp / "render.html"
            svg_text = svg_path.read_text(encoding="utf-8")
            html_path.write_text(
                f"""<!doctype html>
<html>
<head><meta charset="utf-8"><style>
  html, body {{ margin: 0; padding: 0; width: {render_px}px; height: {render_px}px; overflow: hidden; background: transparent; }}
  svg {{ display: block; width: {render_px}px; height: {render_px}px; }}
</style></head>
<body>{svg_text}</body>
</html>""",
                encoding="utf-8",
            )
            subprocess.run(
                [
                    exe,
                    "--headless=new",
                    "--disable-gpu",
                    "--no-sandbox",
                    "--hide-scrollbars",
                    "--force-device-scale-factor=1",
                    "--default-background-color=00000000",
                    f"--window-size={render_px},{render_px}",
                    f"--screenshot={out_png}",
                    html_path.as_uri(),
                ],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            im = Image.open(out_png).convert("RGBA")
            if im.size != (size, size):
                resample = Image.Resampling.BOX if size <= 32 else Image.Resampling.LANCZOS
                im = im.resize((size, size), resample)
            return im
        elif kind == "resvg":
            subprocess.run(
                [exe, "--width", str(size), "--height", str(size), str(svg_path), str(out_png)],
                check=True,
            )
            return Image.open(out_png).convert("RGBA")
        else:  # rsvg-convert
            subprocess.run(
                [exe, "-w", str(size), "-h", str(size), "-o", str(out_png), str(svg_path)],
                check=True,
            )
            return Image.open(out_png).convert("RGBA")


# ---------------------------------------------------------------------------
# Native macOS .icns and Windows .ico writers
# ---------------------------------------------------------------------------

def png_bytes(im: Image.Image) -> bytes:
    buf = io.BytesIO()
    im.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


def write_icns(dest: Path, images_by_size: dict[int, Image.Image]) -> None:
    """
    Write a standard Apple .icns container using PNG-encoded chunks supported by
    macOS 10.7+ through macOS 15+ (Retina @1x/@2x coverage from 16px to 1024px).
    """
    # (OSType, pixel_size)
    chunks_spec = [
        (b"icp4", 16),    # 16x16 @1x
        (b"ic11", 32),    # 16x16 @2x
        (b"icp5", 32),    # 32x32 @1x
        (b"ic12", 64),    # 32x32 @2x
        (b"icp6", 64),    # 64x64 @1x
        (b"ic07", 128),   # 128x128 @1x
        (b"ic13", 256),   # 128x128 @2x
        (b"ic08", 256),   # 256x256 @1x
        (b"ic14", 512),   # 256x256 @2x
        (b"ic09", 512),   # 512x512 @1x
        (b"ic10", 1024),  # 512x512 @2x (1024x1024)
    ]
    encoded_cache: dict[int, bytes] = {}
    body = bytearray()
    for ostype, px_size in chunks_spec:
        if px_size not in encoded_cache:
            encoded_cache[px_size] = png_bytes(images_by_size[px_size])
        payload = encoded_cache[px_size]
        body.extend(ostype)
        body.extend(struct.pack(">I", len(payload) + 8))
        body.extend(payload)

    total_len = len(body) + 8
    with dest.open("wb") as f:
        f.write(b"icns")
        f.write(struct.pack(">I", total_len))
        f.write(body)


def write_ico(dest: Path, images_by_size: dict[int, Image.Image], sizes: list[int]) -> None:
    """
    Write a multi-resolution Windows .ico file with PNG-compressed RGBA frames
    (supported natively since Windows Vista through Windows 11, crisp alpha at all DPIs).
    """
    frames = [(s, png_bytes(images_by_size[s])) for s in sizes]
    count = len(frames)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    entries = bytearray()
    payloads = bytearray()
    for s, data in frames:
        dim = 0 if s >= 256 else s
        entries.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        payloads.extend(data)
        offset += len(data)
    with dest.open("wb") as f:
        f.write(header)
        f.write(entries)
        f.write(payloads)


# ---------------------------------------------------------------------------
# Optional visual contact sheet for QA inspection
# ---------------------------------------------------------------------------

def render_preview_sheet(
    dest: Path,
    std_1024: Image.Image,
    mac_1024: Image.Image,
    std_by_size: dict[int, Image.Image],
    mark_img: Image.Image,
    mono_img: Image.Image,
) -> None:
    W, H = 1440, 880
    sheet = Image.new("RGBA", (W, H), (24, 27, 35, 255))
    draw = ImageDraw.Draw(sheet)

    # Split background: left half dark slate (#14161b), right half light (#f3f5f9)
    draw.rectangle([0, 0, W // 2, H], fill=(20, 22, 27, 255))
    draw.rectangle([W // 2, 0, W, H], fill=(243, 245, 249, 255))
    draw.line([(W // 2, 0), (W // 2, H)], fill=(90, 100, 120, 255), width=2)

    # Top row: Large Standard & macOS previews on Dark and Light backgrounds
    mac_256 = mac_1024.resize((256, 256), Image.Resampling.LANCZOS)
    std_256 = std_1024.resize((256, 256), Image.Resampling.LANCZOS)

    sheet.alpha_composite(mac_256, (60, 56))
    sheet.alpha_composite(std_256, (376, 56))
    sheet.alpha_composite(mac_256, (780, 56))
    sheet.alpha_composite(std_256, (1096, 56))

    # Middle row: All standard sizes (128, 64, 48, 32, 24, 16) on Dark & Light
    row_sizes = [128, 64, 48, 32, 24, 16]
    for base_x in (60, 780):
        x = base_x
        y_base = 490
        for s in row_sizes:
            im = std_by_size[s]
            sheet.alpha_composite(im, (x, y_base - s))
            x += s + 28

    # Bottom row: Transparent brand mark & monochrome mark (white on dark, dark on light)
    mark_140 = mark_img.resize((140, 140), Image.Resampling.LANCZOS)
    sheet.alpha_composite(mark_140, (90, 590))
    sheet.alpha_composite(mark_140, (810, 590))

    mono_140 = mono_img.resize((140, 140), Image.Resampling.LANCZOS)
    # Tint mono to light frost on dark half, deep obsidian on light half
    alpha = mono_140.getchannel("A")
    mono_light = Image.new("RGBA", (140, 140), (229, 233, 242, 255))
    mono_light.putalpha(alpha)
    mono_dark = Image.new("RGBA", (140, 140), (27, 32, 43, 255))
    mono_dark.putalpha(alpha)
    sheet.alpha_composite(mono_light, (300, 590))
    sheet.alpha_composite(mono_dark, (1020, 590))

    # Simulated 1:1 taskbar / titlebar strip previews (16px, 24px, 32px) at 2x zoom for clarity
    for idx, s in enumerate((16, 24, 32)):
        zoomed = std_by_size[s].resize((s * 3, s * 3), Image.Resampling.NEAREST)
        sheet.alpha_composite(zoomed, (500 + idx * 72, 620))
        sheet.alpha_composite(zoomed, (1220 + idx * 72, 620))

    dest.parent.mkdir(parents=True, exist_ok=True)
    sheet.convert("RGB").save(dest, format="PNG")


# ---------------------------------------------------------------------------
# Main pipeline
# ---------------------------------------------------------------------------

def main() -> None:
    parser = argparse.ArgumentParser(description="Generate the GitVein software icon series.")
    parser.add_argument("--preview", type=Path, default=None, help="Optional path for QA contact sheet PNG.")
    args = parser.parse_args()

    backend = detect_rasterizer()
    print(f"[generate_icons] Using SVG rasterizer: {backend[0]} ({backend[1]})")

    PNG_DIR.mkdir(parents=True, exist_ok=True)

    # 1. Write canonical SVG masters
    svg_std = ROOT / "GitVein.svg"
    svg_mac = ROOT / "GitVein-macos.svg"
    svg_small = ROOT / "GitVein-small.svg"
    svg_mark = ROOT / "GitVein-mark.svg"
    svg_mono = ROOT / "GitVein-mono.svg"

    svg_std.write_text(
        build_tile_svg(
            prefix="gv",
            tile_half=472.0,
            squircle_n=5.1,
            shadow_dy=10.0,
            shadow_blur=11.0,
            shadow_opacity=0.26,
            glyph_scale=1.12,
        ),
        encoding="utf-8",
    )
    svg_mac.write_text(
        build_tile_svg(
            prefix="gvm",
            tile_half=412.0,
            squircle_n=5.1,
            shadow_dy=20.0,
            shadow_blur=22.0,
            shadow_opacity=0.44,
            glyph_scale=1.00,
        ),
        encoding="utf-8",
    )
    svg_small.write_text(build_small_svg(), encoding="utf-8")
    svg_mark.write_text(build_mark_svg(), encoding="utf-8")
    svg_mono.write_text(build_mono_svg(), encoding="utf-8")
    print("[generate_icons] Wrote 5 canonical SVG masters.")

    # 2. Rasterize high-res masters & exact 2x-supersampled small-size frames
    std_1024 = rasterize_svg(svg_std, 1024, backend)
    mac_1024 = rasterize_svg(svg_mac, 1024, backend)

    # Save 1024px standard master PNG
    std_1024.save(ROOT / "GitVein-1024.png", format="PNG", optimize=True)

    # Build standard cross-platform PNG ladder (direct 2x-supersampled optical master for <= 32px)
    std_sizes = [16, 24, 32, 48, 64, 128, 256, 512]
    std_by_size: dict[int, Image.Image] = {1024: std_1024}
    for s in std_sizes:
        if s <= 32:
            im = rasterize_svg(svg_small, s, backend)
        else:
            im = std_1024.resize((s, s), Image.Resampling.LANCZOS)
        std_by_size[s] = im
        im.save(PNG_DIR / f"{s}x{s}.png", format="PNG", optimize=True)
    print(f"[generate_icons] Wrote PNG ladder ({', '.join(str(s) for s in std_sizes)} + 1024).")

    # Build macOS ICNS ladder (macOS HIG inset for >= 48px; tighter optical small-size inside HIG box for 16/32px)
    mac_by_size: dict[int, Image.Image] = {1024: mac_1024}
    for s in (16, 32, 64, 128, 256, 512):
        if s <= 32:
            # Slightly inset optical small icon so macOS Dock/Finder mini-icons remain razor sharp
            inner = max(14, round(s * 0.88))
            pad = (s - inner) // 2
            canvas = Image.new("RGBA", (s, s), (0, 0, 0, 0))
            canvas.alpha_composite(rasterize_svg(svg_small, inner, backend), (pad, pad))
            mac_by_size[s] = canvas
        else:
            mac_by_size[s] = mac_1024.resize((s, s), Image.Resampling.LANCZOS)

    icns_path = ROOT / "GitVein.icns"
    write_icns(icns_path, mac_by_size)
    print(f"[generate_icons] Wrote {icns_path.name} ({icns_path.stat().st_size:,} bytes).")

    # Build Windows multi-resolution ICO
    ico_sizes = [16, 24, 32, 48, 64, 128, 256]
    ico_path = ROOT / "GitVein.ico"
    write_ico(ico_path, std_by_size, ico_sizes)
    print(f"[generate_icons] Wrote {ico_path.name} ({ico_path.stat().st_size:,} bytes).")

    # Optional visual contact sheet
    if args.preview is not None:
        mark_img = rasterize_svg(svg_mark, 256, backend)
        mono_img = rasterize_svg(svg_mono, 256, backend)
        render_preview_sheet(args.preview, std_1024, mac_1024, std_by_size, mark_img, mono_img)
        print(f"[generate_icons] Wrote QA preview sheet: {args.preview}")


if __name__ == "__main__":
    main()

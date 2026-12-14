#!/usr/bin/env python3
"""
Emerald Core — App Icon Generator

Generates the full macOS app icon set. Design: a raw, asymmetric emerald
crystal shard cluster (rough gemstone, Obsidian-icon energy) with faceted
light/dark faces, rim light, inner glow and a soft ground reflection on a
dark emerald-tinted rounded-rect background.

The rounded-rect background is kept full-bleed so macOS 26 (Tahoe)'s
squircle treatment crops nothing important; the crystal silhouette fills
~65% of the height for 16 px Dock legibility.

Brand color: sRGB (0.20, 0.78, 0.55) = #33C78C
"""

import os

from PIL import Image, ImageDraw, ImageFilter

# --- Brand Colors (sRGB) ---
EMERALD = (51, 199, 140)         # Primary: rgb(0.20, 0.78, 0.55)
EMERALD_LIGHT = (110, 228, 182)  # Lit facet
EMERALD_LIGHTER = (168, 244, 210)  # Top cap / brightest facet
EMERALD_DARK = (26, 140, 97)     # Shadow facet
EMERALD_DEEP = (13, 84, 58)      # Deepest shadow facet
BG_DARK = (16, 24, 31)           # Dark background
BG_GRADIENT_TOP = (22, 36, 44)   # Background gradient center
WHITE_GLOW = (190, 255, 224)     # Specular / rim light


def lerp_color(c1, c2, t):
    """Linear interpolation between two RGB colors."""
    return tuple(int(c1[i] + (c2[i] - c1[i]) * t) for i in range(3))


def s_pts(points, scale):
    """Scale a list of 1024-space points to the target size."""
    return [(x * scale, y * scale) for x, y in points]


# ---------------------------------------------------------------------------
# Crystal geometry — authored in 1024-space.
#
# Main shard: tall asymmetric column, apex tilted right, split by an
# internal ridge so the left faces sit in shadow and the right faces catch
# the top-right light. Two companion shards ground the cluster ("원석").
# ---------------------------------------------------------------------------

# Main shard outline
A = (596, 104)    # apex (sharp, leaning right)
B = (336, 330)    # upper-left shoulder (lower — asymmetric)
C = (736, 232)    # upper-right shoulder (higher)
D = (300, 574)    # mid-left
E = (748, 548)    # mid-right
F = (398, 872)    # base-left
G = (652, 886)    # base-right
BASE = (532, 936) # broken base point

# Internal ridge (apex → base)
R1 = (540, 330)
R2 = (498, 596)
R3 = (522, 880)

# Facets drawn back-to-front: (points, fill)
MAIN_FACETS = [
    ([A, B, R1], EMERALD),                 # top-left face
    ([A, R1, C], EMERALD_LIGHTER),         # top-right face (lightest)
    ([B, D, R2, R1], EMERALD_DARK),        # mid-left face
    ([C, E, R2, R1], EMERALD_LIGHT),       # mid-right face
    ([D, F, R3, R2], EMERALD_DEEP),        # low-left face (deepest)
    ([E, G, R3, R2], EMERALD_DARK),        # low-right face
    ([F, BASE, R3], EMERALD_DEEP),         # base-left chip
    ([G, BASE, R3], lerp_color(EMERALD_DEEP, EMERALD_DARK, 0.5)),  # base-right chip
]

MAIN_OUTLINE = [A, C, E, G, BASE, F, D, B]

MAIN_EDGES = [
    (A, B), (A, C), (B, D), (C, E), (D, F), (E, G),
    (F, BASE), (G, BASE),
    (A, R1), (R1, R2), (R2, R3),          # ridge
    (B, R1), (C, R1), (D, R2), (E, R2), (F, R3), (G, R3),
]

# Left companion shard (in front of the main base-left)
LA = (268, 596)   # apex
LB = (196, 764)
LC = (238, 912)
LD = (362, 902)
LE = (372, 706)
LR = (306, 736)   # ridge point

LEFT_FACETS = [
    ([LA, LB, LC, LR], EMERALD_DEEP),
    ([LA, LR, LD, LE], EMERALD_DARK),
    ([LR, LC, LD], lerp_color(EMERALD_DEEP, EMERALD_DARK, 0.4)),
]
LEFT_OUTLINE = [LA, LE, LD, LC, LB]
LEFT_EDGES = [(LA, LB), (LA, LE), (LB, LC), (LC, LD), (LD, LE), (LA, LR), (LR, LC)]

# Right companion shard (small, tucked behind main base-right)
RA = (798, 716)
RB = (852, 812)
RC = (810, 904)
RD = (730, 896)

RIGHT_FACETS = [
    ([RA, RB, RC], EMERALD_DARK),
    ([RA, RC, RD], EMERALD_DEEP),
]
RIGHT_OUTLINE = [RA, RB, RC, RD]
RIGHT_EDGES = [(RA, RB), (RB, RC), (RC, RD), (RD, RA), (RA, RC)]

# Rim-light edges (thin bright lines on light-facing edges)
RIM_EDGES = [(A, C), (C, E), (A, R1)]

# Specular streak on the top-right face (elongated quad)
SPECULAR = [(596, 200), (652, 252), (612, 416), (566, 366)]


def draw_highlights(scale, size, thin_w):
    """Rim light + specular on their own layer.

    ImageDraw REPLACES pixels (no alpha blending), so semi-transparent
    highlights must live on a separate layer and be alpha-composited —
    drawing them into the cluster layer punches see-through holes.
    """
    layer = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    for p1, p2 in RIM_EDGES:
        d.line(s_pts([p1, p2], scale), fill=(*WHITE_GLOW, 150), width=thin_w)
    d.polygon(s_pts(SPECULAR, scale), fill=(*WHITE_GLOW, 46))
    hx, hy = 612 * scale, 244 * scale
    max_r = 30 * scale
    for i in range(8, 0, -1):
        t = i / 8
        r = max_r * t
        alpha = int(110 * (1 - t * t))
        d.ellipse([hx - r, hy - r, hx + r, hy + r], fill=(*WHITE_GLOW, alpha))
    return layer.filter(ImageFilter.GaussianBlur(radius=max(1, int(2 * scale))))


def draw_cluster(d, scale, line_w, thin_w):
    """Draw shards back-to-front with facet lines onto ImageDraw `d`."""
    edge_color = (*EMERALD_DEEP, 150)
    inner_color = (*EMERALD_DEEP, 95)

    # Rear companion first
    for pts, fill in RIGHT_FACETS:
        d.polygon(s_pts(pts, scale), fill=fill)
    for p1, p2 in RIGHT_EDGES:
        d.line(s_pts([p1, p2], scale), fill=inner_color, width=thin_w)

    # Main shard
    for pts, fill in MAIN_FACETS:
        d.polygon(s_pts(pts, scale), fill=fill)
    for p1, p2 in MAIN_EDGES:
        d.line(s_pts([p1, p2], scale), fill=inner_color, width=thin_w)
    d.line(s_pts(MAIN_OUTLINE + [MAIN_OUTLINE[0]], scale), fill=edge_color, width=line_w)

    # Front companion
    for pts, fill in LEFT_FACETS:
        d.polygon(s_pts(pts, scale), fill=fill)
    for p1, p2 in LEFT_EDGES:
        d.line(s_pts([p1, p2], scale), fill=inner_color, width=thin_w)
    d.line(s_pts(LEFT_OUTLINE + [LEFT_OUTLINE[0]], scale), fill=edge_color, width=thin_w)



def create_icon(size):
    """Create a single icon image at the specified pixel size."""
    scale = size / 1024.0
    cx = size / 2

    corner_radius = int(228 * scale)  # macOS icon corner radius (~22.3%)
    line_w = max(1, int(3 * scale))
    thin_w = max(1, int(2 * scale))

    # --- Background: rounded rect + centered radial gradient ---
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    bg_draw = ImageDraw.Draw(img)
    bg_draw.rounded_rectangle(
        [0, 0, size - 1, size - 1], radius=corner_radius, fill=BG_DARK
    )

    gradient = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    grad_draw = ImageDraw.Draw(gradient)
    gcy = size * 0.46
    steps = 60
    for i in range(steps, 0, -1):
        t = i / steps
        r = size * 0.58 * t
        color = lerp_color(BG_GRADIENT_TOP, BG_DARK, t)
        alpha = int(70 * (1 - t))
        grad_draw.ellipse(
            [cx - r, gcy - r * 0.85, cx + r, gcy + r * 0.85],
            fill=(*color, alpha),
        )
    img = Image.alpha_composite(img, gradient)

    # --- Glow behind the cluster ---
    glow = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    glow_draw = ImageDraw.Draw(glow)
    glow_draw.polygon(s_pts(MAIN_OUTLINE, scale), fill=(*EMERALD, 46))
    glow_draw.polygon(s_pts(LEFT_OUTLINE, scale), fill=(*EMERALD, 30))
    glow = glow.filter(ImageFilter.GaussianBlur(radius=max(1, int(34 * scale))))
    img = Image.alpha_composite(img, glow)

    # --- Ground shadow + faint reflection under the cluster ---
    ground = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    ground_draw = ImageDraw.Draw(ground)
    gy = 918 * scale
    ground_draw.ellipse(
        [190 * scale, gy - 26 * scale, 860 * scale, gy + 40 * scale],
        fill=(0, 0, 0, 90),
    )
    ground_draw.ellipse(
        [300 * scale, gy + 4 * scale, 760 * scale, gy + 46 * scale],
        fill=(*EMERALD_DARK, 40),
    )
    ground = ground.filter(ImageFilter.GaussianBlur(radius=max(1, int(14 * scale))))
    img = Image.alpha_composite(img, ground)

    # --- Crystal cluster ---
    cluster = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw_cluster(ImageDraw.Draw(cluster), scale, line_w, thin_w)
    img = Image.alpha_composite(img, cluster)
    img = Image.alpha_composite(img, draw_highlights(scale, size, thin_w))

    # --- Clip everything to the rounded rect ---
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, size - 1, size - 1], radius=corner_radius, fill=255
    )
    final = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    final.paste(img, mask=mask)
    return final


def main():
    """Generate all macOS app icon sizes."""
    icon_specs = [
        ("icon_16x16",       16,  1,   16),
        ("icon_16x16@2x",    16,  2,   32),
        ("icon_32x32",       32,  1,   32),
        ("icon_32x32@2x",    32,  2,   64),
        ("icon_128x128",    128,  1,  128),
        ("icon_128x128@2x", 128,  2,  256),
        ("icon_256x256",    256,  1,  256),
        ("icon_256x256@2x", 256,  2,  512),
        ("icon_512x512",    512,  1,  512),
        ("icon_512x512@2x", 512,  2, 1024),
    ]

    script_dir = os.path.dirname(os.path.abspath(__file__))
    output_dir = os.path.normpath(os.path.join(
        script_dir, "..", "EmeraldCore", "Resources",
        "Assets.xcassets", "AppIcon.appiconset",
    ))
    os.makedirs(output_dir, exist_ok=True)

    print("Generating Emerald Core app icon set (raw crystal)...")
    master = create_icon(1024)

    unique_sizes = sorted({spec[3] for spec in icon_specs}, reverse=True)
    cache = {}
    for px in unique_sizes:
        cache[px] = master if px == 1024 else master.resize((px, px), Image.LANCZOS)

    for filename, _pt, _sc, px in icon_specs:
        filepath = os.path.join(output_dir, f"{filename}.png")
        cache[px].save(filepath, "PNG", optimize=True)
        print(f"  ✅ {filename}.png ({px}×{px}px)")

    print(f"\nGenerated {len(icon_specs)} icons in:\n  {output_dir}")


if __name__ == "__main__":
    main()

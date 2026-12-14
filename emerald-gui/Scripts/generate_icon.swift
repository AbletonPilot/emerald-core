#!/usr/bin/env swift
// Emerald Core — App Icon Generator (Core Graphics)
//
// Renders the approved raw-crystal icon (docs/design-direction.md §1) as vector
// drawing at every size, so each PNG is anti-aliased at its own resolution instead
// of being downscaled. Crystal geometry is the same as generate_icon.py, which is
// kept as the original source; this version adds gradient facets, an emerald-tinted
// background, rim light, glow and a ground reflection.
//
// Since 2026-10-30 the icon is the main crystal alone: the two small side shards are gone
// and the crystal is scaled up and centred to keep the balance (`crystalPlacement`). The
// three-crystal version is kept in _archive/AppIcon-three-crystals-2026-10-30.
//
// Usage: swift generate_icon.swift <AppIcon.appiconset directory>
//        swift generate_icon.swift --layer <crystal.png>
//
// The PNGs are full-bleed artwork for the asset catalog. `--layer` writes the crystal
// alone on a transparent 1024 canvas, the foreground layer of AppIcon.icon (Icon Composer),
// which macOS 26 renders with the system shape, shadow and appearance variants.

import AppKit
import CoreGraphics

typealias P = CGPoint
func p(_ x: CGFloat, _ y: CGFloat) -> P { P(x: x, y: y) }

struct RGB { let r, g, b: CGFloat }
func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat) -> RGB { RGB(r: r / 255, g: g / 255, b: b / 255) }
func color(_ c: RGB, _ a: CGFloat = 1) -> CGColor { CGColor(srgbRed: c.r, green: c.g, blue: c.b, alpha: a) }
func mix(_ a: RGB, _ b: RGB, _ t: CGFloat) -> RGB { RGB(r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t) }
func lighter(_ c: RGB, _ t: CGFloat) -> RGB { mix(c, RGB(r: 1, g: 1, b: 1), t) }
func darker(_ c: RGB, _ t: CGFloat) -> RGB { mix(c, RGB(r: 0, g: 0, b: 0), t) }

// Brand palette (sRGB) — #33C78C is Theme.emerald.
let emerald = rgb(51, 199, 140)
let emeraldLight = rgb(110, 228, 182)
let emeraldLighter = rgb(168, 244, 210)
let emeraldDark = rgb(26, 140, 97)
let emeraldDeep = rgb(13, 84, 58)
let glowWhite = rgb(200, 255, 230)

// Crystal geometry in 1024-space, y down (same points as generate_icon.py).
let A = p(596, 104), B = p(336, 330), C = p(736, 232), D = p(300, 574), E = p(748, 548)
let F = p(398, 872), G = p(652, 886), BASE = p(532, 936)
let R1 = p(540, 330), R2 = p(498, 596), R3 = p(522, 880)

let mainFacets: [([P], RGB)] = [
    ([A, B, R1], emerald),
    ([A, R1, C], emeraldLighter),
    ([B, D, R2, R1], emeraldDark),
    ([C, E, R2, R1], emeraldLight),
    ([D, F, R3, R2], emeraldDeep),
    ([E, G, R3, R2], emeraldDark),
    ([F, BASE, R3], emeraldDeep),
    ([G, BASE, R3], mix(emeraldDeep, emeraldDark, 0.5)),
]
let mainEdges: [(P, P)] = [
    (A, B), (A, C), (B, D), (C, E), (D, F), (E, G), (F, BASE), (G, BASE),
    (A, R1), (R1, R2), (R2, R3), (B, R1), (C, R1), (D, R2), (E, R2), (F, R3), (G, R3),
]
let rimEdges: [(P, P)] = [(A, C), (C, E), (A, R1)]
let specular = [p(596, 200), p(652, 252), p(612, 416), p(566, 366)]

/// Where the crystal sits without its side shards: bounding-box centre (524, 520) in the
/// original geometry, moved to the horizontal centre and scaled by 4 %, which keeps about
/// 75 px above the apex and room for the ground below.
func crystalPlacement(_ ctx: CGContext) {
    ctx.translateBy(x: 512, y: 510)
    ctx.scaleBy(x: 1.04, y: 1.04)
    ctx.translateBy(x: -524, y: -520)
}

func polygon(_ points: [P]) -> CGPath {
    let path = CGMutablePath()
    path.addLines(between: points)
    path.closeSubpath()
    return path
}

func linear(_ ctx: CGContext, _ colors: [CGColor], from: P, to: P) {
    let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: colors as CFArray, locations: nil)!
    ctx.drawLinearGradient(gradient, start: from, end: to, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
}

func radial(_ ctx: CGContext, _ colors: [CGColor], at center: P, radius: CGFloat) {
    let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: colors as CFArray, locations: nil)!
    ctx.drawRadialGradient(gradient, startCenter: center, startRadius: 0, endCenter: center, endRadius: radius, options: [])
}

/// A facet lit from the top right: lighter at its highest point, deeper at its lowest.
func facet(_ ctx: CGContext, _ points: [P], _ base: RGB) {
    let top = points.min { $0.y < $1.y }!, bottom = points.max { $0.y < $1.y }!
    ctx.saveGState()
    ctx.addPath(polygon(points))
    ctx.clip()
    linear(ctx, [color(lighter(base, 0.08)), color(darker(base, 0.18))], from: top, to: bottom)
    ctx.restoreGState()
}

func strokeEdges(_ ctx: CGContext, _ edges: [(P, P)], _ c: CGColor, width: CGFloat) {
    ctx.setStrokeColor(c)
    ctx.setLineWidth(width)
    ctx.setLineCap(.round)
    for (a, b) in edges {
        ctx.move(to: a)
        ctx.addLine(to: b)
    }
    ctx.strokePath()
}

func render(pixels: Int, background: Bool = true) -> CGImage {
    let size = CGFloat(pixels)
    let ctx = CGContext(data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpace(name: CGColorSpace.sRGB)!,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.interpolationQuality = .high
    ctx.setShouldAntialias(true)
    // Work in 1024-space with y down, like the geometry.
    ctx.translateBy(x: 0, y: size)
    ctx.scaleBy(x: size / 1024, y: -size / 1024)
    let small = pixels <= 64
    let hairline = 1024 / size // one device pixel in 1024-space

    // Background: full-bleed rounded square, emerald-tinted dark with a lit centre.
    let body = CGPath(roundedRect: CGRect(x: 0, y: 0, width: 1024, height: 1024), cornerWidth: 228, cornerHeight: 228, transform: nil)
    ctx.saveGState()
    ctx.addPath(body)
    ctx.clip()
    if background {
        linear(ctx, [color(rgb(14, 32, 30)), color(rgb(6, 12, 14))], from: p(512, 0), to: p(512, 1024))
        radial(ctx, [color(rgb(28, 78, 62), 0.6), color(rgb(28, 78, 62), 0)], at: p(540, 470), radius: 520)
    }
    ctx.saveGState()
    crystalPlacement(ctx)
    // Glow behind the crystal.
    radial(ctx, [color(emerald, 0.20), color(emerald, 0)], at: p(540, 560), radius: 380)
    // Ground: a soft shadow with an emerald reflection.
    ctx.saveGState()
    ctx.translateBy(x: 524, y: 928)
    ctx.scaleBy(x: 1, y: 0.13)
    radial(ctx, [color(rgb(0, 0, 0), 0.55), color(rgb(0, 0, 0), 0)], at: .zero, radius: 330)
    radial(ctx, [color(emerald, 0.22), color(emerald, 0)], at: .zero, radius: 240)
    ctx.restoreGState()

    for (points, base) in mainFacets { facet(ctx, points, base) }
    if !small {
        strokeEdges(ctx, mainEdges, color(rgb(6, 52, 36), 0.55), width: max(2, hairline))
    }
    // Rim light on the edges facing the light, then the specular streak and hotspot.
    strokeEdges(ctx, rimEdges, color(glowWhite, small ? 0.45 : 0.65), width: max(small ? 5 : 3.5, hairline))
    ctx.addPath(polygon(specular))
    ctx.setFillColor(color(glowWhite, 0.16))
    ctx.fillPath()
    radial(ctx, [color(glowWhite, 0.55), color(glowWhite, 0)], at: p(612, 244), radius: 44)
    ctx.restoreGState()

    // A faint top highlight and bottom shade on the body edge for depth.
    if background {
        ctx.addPath(body)
        ctx.setStrokeColor(color(rgb(255, 255, 255), 0.07))
        ctx.setLineWidth(max(6, 2 * hairline))
        ctx.strokePath()
    }
    ctx.restoreGState()
    return ctx.makeImage()!
}

if CommandLine.arguments.count > 2, CommandLine.arguments[1] == "--layer" {
    let rep = NSBitmapImageRep(cgImage: render(pixels: 1024, background: false))
    try rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[2]))
    print("wrote layer \(CommandLine.arguments[2])")
    exit(0)
}
let output = URL(fileURLWithPath: CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ".")
let files: [(String, Int)] = [
    ("icon_16x16.png", 16), ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32), ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128), ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256), ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512), ("icon_512x512@2x.png", 1024),
]
for (name, pixels) in files {
    let rep = NSBitmapImageRep(cgImage: render(pixels: pixels))
    try rep.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent(name))
    print("wrote \(name) \(pixels)px")
}

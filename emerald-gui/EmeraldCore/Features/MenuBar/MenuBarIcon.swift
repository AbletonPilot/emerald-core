import AppKit

/// The menu bar icon: the app icon's single crystal, solid with its facet seams cut out, as a
/// template image so the menu bar tints it for light and dark.
enum MenuBarIcon {
    static func image(size: CGFloat = 18) -> NSImage {
        let image = NSImage(size: NSSize(width: size, height: size), flipped: true) { rect in
            let outline = CrystalGeometry.outline
            let xs = outline.map(\.x), ys = outline.map(\.y)
            let width = xs.max()! - xs.min()!, height = ys.max()! - ys.min()!
            // Fit the silhouette's height with a point of air above and below.
            let scale = (rect.height - 2) / height
            let origin = CGPoint(x: rect.midX - (xs.min()! + width / 2) * scale, y: rect.minY + 1 - ys.min()! * scale)
            func point(_ p: CGPoint) -> CGPoint { CGPoint(x: origin.x + p.x * scale, y: origin.y + p.y * scale) }

            let body = NSBezierPath()
            body.move(to: point(outline[0]))
            outline.dropFirst().forEach { body.line(to: point($0)) }
            body.close()
            NSColor.black.setFill()
            body.fill()

            // Facet seams, cut out of the solid shape.
            NSGraphicsContext.current?.compositingOperation = .destinationOut
            let seams = NSBezierPath()
            seams.lineWidth = max(1, size / 14)
            seams.lineJoinStyle = .round
            let g = CrystalGeometry.self
            for line in [[g.upperLeft, g.ridgeUpper, g.upperRight], [g.apex, g.ridgeUpper, g.ridgeMid, g.ridgeLower],
                         [g.midLeft, g.ridgeMid, g.midRight], [g.baseLeft, g.ridgeLower, g.baseRight]] {
                seams.move(to: point(line[0]))
                line.dropFirst().forEach { seams.line(to: point($0)) }
            }
            seams.stroke()
            return true
        }
        image.isTemplate = true
        return image
    }
}

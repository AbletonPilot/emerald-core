#if DEBUG
import AppKit
import QuartzCore

/// DEBUG-only measurement aids for scrolling performance, never in a LocalRelease build.
/// `-uiTestOpenTool <tool>` opens a tool at launch without an accessibility client, and
/// `-uiTestFrameProbe <delay>,<duration>` records main-thread frame intervals with the screen's
/// display link and writes a one-line summary to the temporary folder (frame-probe.txt). With
/// `-uiTestProbeScroll <points per frame>` the probe scrolls the window's largest scroll view down
/// for the first half and back up for the second, one step per frame: the same row building,
/// layout and drawing as a user's scroll, without posting events or moving the pointer.
@MainActor
enum DebugFrameProbe {
    static func start(appState: AppState) {
        let arguments = ProcessInfo.processInfo.arguments
        if let index = arguments.firstIndex(of: "-uiTestOpenTool"), arguments.indices.contains(index + 1),
           let tool = SidebarSection.allCases.first(where: { String(describing: $0) == arguments[index + 1] }) {
            appState.open(tool)
        }
        guard let index = arguments.firstIndex(of: "-uiTestFrameProbe"), arguments.indices.contains(index + 1) else { return }
        let parts = arguments[index + 1].split(separator: ",").compactMap { Double($0) }
        guard parts.count == 2 else { return }
        let speed = arguments.firstIndex(of: "-uiTestProbeScroll").flatMap {
            arguments.indices.contains($0 + 1) ? Double(arguments[$0 + 1]) : nil
        } ?? 0
        DispatchQueue.main.asyncAfter(deadline: .now() + parts[0]) {
            Recorder.shared.begin(duration: parts[1], scrollSpeed: speed)
        }
    }

    /// `-uiTestFixtureThumbnails`: forty real JPEGs (2400 × 1600) in this test process's temporary
    /// folder, made once, for the Large Files fixture rows' QuickLook thumbnails.
    static func thumbnailSamples() -> [URL]? {
        guard ProcessInfo.processInfo.arguments.contains("-uiTestFixtureThumbnails") else { return nil }
        return samples
    }

    private static let samples: [URL]? = {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("EmeraldThumbnailFixture", isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var urls: [URL] = []
        var generator = SystemRandomNumberGenerator()
        for index in 0..<40 {
            let url = folder.appendingPathComponent("photo-\(index).jpg")
            if !FileManager.default.fileExists(atPath: url.path) {
                guard let context = CGContext(data: nil, width: 2400, height: 1600, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { continue }
                for _ in 0..<60 {
                    context.setFillColor(CGColor(srgbRed: .random(in: 0...1, using: &generator), green: .random(in: 0...1, using: &generator),
                                                 blue: .random(in: 0...1, using: &generator), alpha: 1))
                    context.fill(CGRect(x: .random(in: 0..<2400, using: &generator), y: .random(in: 0..<1600, using: &generator),
                                        width: .random(in: 80..<900, using: &generator), height: .random(in: 80..<700, using: &generator)))
                }
                guard let image = context.makeImage(),
                      let data = NSBitmapImageRep(cgImage: image).representation(using: .jpeg, properties: [.compressionFactor: 0.85])
                else { continue }
                try? data.write(to: url)
            }
            urls.append(url)
        }
        return urls.isEmpty ? nil : urls
    }()

    private final class Recorder: NSObject {
        static let shared = Recorder()
        private var link: CADisplayLink?
        private var stamps: [CFTimeInterval] = []
        private var end: CFTimeInterval = 0
        private var start: CFTimeInterval = 0
        private var speed: Double = 0
        private weak var scrollView: NSScrollView?
        private var scrolled: CGFloat = 0

        @MainActor func begin(duration: Double, scrollSpeed: Double) {
            guard let screen = NSScreen.main else { return }
            stamps = []
            start = CACurrentMediaTime()
            end = start + duration
            speed = scrollSpeed
            // The app's main window: the largest visible one (a status item or panel can come first).
            let window = NSApp.windows.filter { $0.isVisible && $0.contentView != nil }
                .max { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }
            scrollView = Self.largestScrollView(in: window?.contentView)
            let link = screen.displayLink(target: self, selector: #selector(tick(_:)))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        /// The list: the scroll view with the most content beyond its visible height.
        private static func largestScrollView(in view: NSView?) -> NSScrollView? {
            guard let view else { return nil }
            var best: NSScrollView?
            var stack = [view]
            while let next = stack.popLast() {
                if let scroll = next as? NSScrollView, let document = scroll.documentView,
                   document.frame.height > (best?.documentView?.frame.height ?? 0) {
                    best = scroll
                }
                stack += next.subviews
            }
            return best
        }

        @objc private func tick(_ link: CADisplayLink) {
            stamps.append(link.timestamp)
            if speed > 0, let scrollView {
                let half = (end - start) / 2
                let down = CACurrentMediaTime() - start < half
                let maxY = max(0, (scrollView.documentView?.frame.height ?? 0) - scrollView.contentView.bounds.height)
                var origin = scrollView.contentView.bounds.origin
                origin.y = min(maxY, max(0, origin.y + (down ? speed : -speed)))
                scrolled += abs(origin.y - scrollView.contentView.bounds.origin.y)
                scrollView.contentView.scroll(to: origin)
                scrollView.reflectScrolledClipView(scrollView.contentView)
            }
            guard CACurrentMediaTime() >= end else { return }
            link.invalidate()
            self.link = nil
            let nominal = link.targetTimestamp - link.timestamp
            write(nominal: nominal > 0 ? nominal : 1.0 / 60)
        }

        private func write(nominal: CFTimeInterval) {
            let intervals = zip(stamps.dropFirst(), stamps).map { ($0 - $1) * 1000 }.sorted()
            guard !intervals.isEmpty else { return }
            let total = intervals.reduce(0, +)
            func percentile(_ p: Double) -> Double { intervals[min(intervals.count - 1, Int(Double(intervals.count) * p))] }
            let hitches = intervals.filter { $0 > nominal * 1000 * 1.5 }
            let line = String(format: "frames=%d fps=%.1f p50=%.1fms p95=%.1fms max=%.1fms hitches=%d hitchesOver33ms=%d nominal=%.1fms scrolledPoints=%.0f",
                              intervals.count, Double(intervals.count) / (total / 1000), percentile(0.5), percentile(0.95),
                              intervals.last ?? 0, hitches.count, intervals.filter { $0 > 33.4 }.count, nominal * 1000, scrolled)
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("frame-probe.txt")
            try? (line + "\n").write(to: url, atomically: true, encoding: .utf8)
        }
    }
}
#endif

import AppKit
import XCTest

/// A layout defect a person would see, found from one accessibility snapshot of the window.
struct LayoutViolation: CustomStringConvertible, Hashable {
    enum Kind: String, CaseIterable { case wrap, truncation, overlap, outOfBounds, columns }
    let kind: Kind
    let element: String
    var description: String { "\(kind.rawValue): \(element)" }
}

/// Frame-based layout checks over an `XCUIElementSnapshot`. What counts and the tolerances:
/// - wrap: a control title, or a text of at most `shortText` characters that is not a sentence
///   (no closing `sentenceEnds`), laid out on two or more lines. Line count comes from the frame
///   height and the system font's line height.
/// - truncation: a text or control title whose full label is wider than its frame by more than
///   `widthTolerance` while the frame holds one line (SwiftUI keeps the full label). A pop-up
///   button is measured by its chosen item and an empty text field by its placeholder: the
///   strings they draw.
/// - overlap: two visible leaf elements intersecting by more than `overlapTolerance` points in
///   both directions, after clipping each to its scroll views and the window.
/// - outOfBounds: a visible element more than `boundsTolerance` points outside the window, or
///   horizontally outside the scroll view it sits in.
/// - columns: an identifier repeated in three or more visible rows whose name says it is a
///   value column (size, count, age, date, percent) with neither its left nor its right edges
///   within `columnTolerance` points.
/// Exceptions are per screen, keyed by identifier or exact label, with a reason at the call site.
enum LayoutQualityGate {
    static let widthTolerance: CGFloat = 1.08
    static let overlapTolerance: CGFloat = 2
    static let boundsTolerance: CGFloat = 1
    static let columnTolerance: CGFloat = 2
    static let shortText = 24
    static let iconControlRatio: CGFloat = 2.5
    static let iconControl = CGSize(width: 36, height: 30)
    static let listSeparators = [", ", "、", "，"]
    /// A short CJK sentence fits in 24 characters and may wrap like any other sentence.
    static let sentenceEnds: [Character] = [".", "。", "!", "！", "?", "？"]
    static let columnWords = ["size", "count", "age", "date", "percent"]
    /// Components drawn as a few fixed-size words and spoken as a sentence (SwiftUI exposes only
    /// the spoken string), so their drawn text can't be measured; they never wrap or cut by
    /// construction (`fixedSize`). Overlap and bounds are still checked. `infoRow` draws its
    /// title and speaks "title: description". Status chips (`StatusChip`: one line, `fixedSize`,
    /// its capsule padding reads as a second line) are named `<tool>.safety.<id>`,
    /// `<tool>.scope.<id>`, `<tool>.total.<id>` and `<tool>.count.<id>`.
    static let spokenOnlyIDs: Set<String> = [
        "summaryPill", "categoryBadge", "infoRow", "systemJunk.idle.access", "systemJunk.idle.scanOnly",
        "devJunk.library.path", "performance.readOnlyNotice",
    ]

    static func isSpokenOnly(_ identifier: String) -> Bool {
        let parts = identifier.split(separator: ".")
        return spokenOnlyIDs.contains(identifier)
            || (parts.count >= 3 && ["safety", "scope", "total", "count"].contains(parts[parts.count - 2]))
    }

    private static let leafTypes: Set<XCUIElement.ElementType> = [
        .staticText, .button, .checkBox, .radioButton, .popUpButton, .menuButton, .slider,
        .textField, .searchField, .link, .image, .toggle, .segmentedControl, .stepper,
    ]
    private static let controlTypes: Set<XCUIElement.ElementType> = [
        .button, .checkBox, .radioButton, .popUpButton, .menuButton, .link, .toggle, .segmentedControl,
        .textField, .searchField,
    ]

    struct Item {
        let snapshot: XCUIElementSnapshot
        let visible: CGRect
        let scrollFrames: [CGRect]
        let ancestorIDs: [String]
        var type: XCUIElement.ElementType { snapshot.elementType }
        var frame: CGRect { snapshot.frame }
        // On macOS a static text's string is its value; controls carry theirs in label or title.
        var text: String { LayoutQualityGate.text(of: snapshot) }
        var name: String {
            "\(type.rawValue) '\(text.prefix(48))'\(snapshot.identifier.isEmpty ? "" : " id=\(snapshot.identifier)") \(frame.integral)"
        }
    }

    /// Every element the checks looked at, with its text fit: the evidence for a passing screen.
    static func inventory(of root: XCUIElementSnapshot, window: CGRect) -> String {
        var items: [Item] = []
        collect(root, clip: window, scrollFrames: [], ancestorIDs: [], into: &items)
        return items.map { "\($0.name) fit=\(textFit($0)) label=\($0.snapshot.label.prefix(40)) value=\(String(describing: $0.snapshot.value ?? "").prefix(40))" }
            .joined(separator: "\n")
    }

    /// The scroll view with this frame and identifier in `root`.
    static func scrollView(_ frame: CGRect, identifier: String, in root: XCUIElementSnapshot) -> XCUIElementSnapshot? {
        if root.elementType == .scrollView, root.identifier == identifier, root.frame == frame { return root }
        for child in root.children { if let found = scrollView(frame, identifier: identifier, in: child) { return found } }
        return nil
    }

    /// A scroll view's whole content as text: every element below it with its type, words, state
    /// and place inside the scroll view, and the scroll view's size.
    static func content(of scrollView: XCUIElementSnapshot) -> String {
        let frame = scrollView.frame
        var lines = ["\(frame.size)"]
        func walk(_ node: XCUIElementSnapshot) {
            let place = node.frame.offsetBy(dx: -frame.minX, dy: -frame.minY)
            lines.append("\(node.elementType.rawValue)|\(node.identifier)|\(node.label)|\(node.title)|"
                         + "\(String(describing: node.value))|\(node.isSelected)|\(node.isEnabled)|\(place)")
            node.children.forEach(walk)
        }
        scrollView.children.forEach(walk)
        return lines.joined(separator: "\n")
    }

    /// Nothing to scroll to: the content starts at the top and ends at least `margin` above the
    /// bottom. A lazy list lays its next row out within that margin, so it would be on screen.
    static func showsAll(_ scrollView: XCUIElementSnapshot, margin: CGFloat = 44) -> Bool {
        var top = CGFloat.infinity, bottom = -CGFloat.infinity
        func walk(_ node: XCUIElementSnapshot) {
            if !node.frame.isEmpty { top = min(top, node.frame.minY); bottom = max(bottom, node.frame.maxY) }
            node.children.forEach(walk)
        }
        scrollView.children.forEach(walk)
        return top >= scrollView.frame.minY && bottom <= scrollView.frame.maxY - margin
    }

    static func visibleNames(in root: XCUIElementSnapshot, window: CGRect) -> Set<String> {
        var items: [Item] = []
        collect(root, clip: window, scrollFrames: [], ancestorIDs: [], into: &items)
        return Set(items.map(\.name))
    }

    static func violations(in root: XCUIElementSnapshot, window: CGRect,
                           exceptions: [String: Set<LayoutViolation.Kind>] = [:]) -> [LayoutViolation] {
        // With a sheet open only the sheet is checked: the window under it is covered on purpose.
        let sheet = root.children.first { $0.elementType == .sheet }
        let checked = sheet ?? root
        let bounds = sheet?.frame ?? window
        var items: [Item] = []
        collect(checked, clip: bounds, scrollFrames: [], ancestorIDs: [], into: &items)
        var found: [LayoutViolation] = []
        func excused(_ kind: LayoutViolation.Kind, _ item: Item) -> Bool {
            exceptions[item.snapshot.identifier]?.contains(kind) == true || exceptions[item.text]?.contains(kind) == true
        }
        func add(_ kind: LayoutViolation.Kind, _ item: Item) {
            if !excused(kind, item) { found.append(LayoutViolation(kind: kind, element: item.name)) }
        }
        for item in items where !isSpokenOnly(item.snapshot.identifier) {
            switch textFit(item) {
            case .wrapped where controlTypes.contains(item.type)
                || (item.text.count <= shortText && item.text.last.map(sentenceEnds.contains) != true): add(.wrap, item)
            case .truncated: add(.truncation, item)
            default: break
            }
        }
        for item in items {
            let horizontalLimit = item.scrollFrames.last ?? bounds
            if item.frame.minX < horizontalLimit.minX - boundsTolerance
                || item.frame.maxX > horizontalLimit.maxX + boundsTolerance
                || (item.scrollFrames.isEmpty
                    && (item.frame.minY < bounds.minY - boundsTolerance || item.frame.maxY > bounds.maxY + boundsTolerance)) {
                add(.outOfBounds, item)
            }
        }
        let leaves = items.filter { $0.snapshot.children.allSatisfy { !leafTypes.contains($0.elementType) } }
        for (index, first) in leaves.enumerated() {
            for second in leaves[(index + 1)...] {
                let shared = first.visible.intersection(second.visible)
                guard shared.width > overlapTolerance, shared.height > overlapTolerance else { continue }
                // An element drawn inside another (an icon in its button) is one control, not two.
                if first.visible.contains(second.visible) && second.type == .image { continue }
                if second.visible.contains(first.visible) && first.type == .image { continue }
                if !excused(.overlap, first), !excused(.overlap, second) {
                    found.append(LayoutViolation(kind: .overlap, element: "\(first.name) × \(second.name)"))
                }
            }
        }
        let columns = Dictionary(grouping: items.filter { item in
            let last = item.snapshot.identifier.split(separator: ".").last.map { $0.lowercased() } ?? ""
            return columnWords.contains { last.contains($0) }
        }, by: { $0.snapshot.identifier })
        for (_, cells) in columns where cells.count >= 3 {
            let lefts = cells.map(\.frame.minX), rights = cells.map(\.frame.maxX)
            if lefts.max()! - lefts.min()! > columnTolerance, rights.max()! - rights.min()! > columnTolerance {
                add(.columns, cells[0])
            }
        }
        return found
    }

    /// The drawn string: a static text's value (its label may be a longer spoken one, such as a
    /// full count behind a short "1.2M"), a pop-up button's chosen item and an empty text field's
    /// placeholder; a control's title, else its label.
    static func text(of snapshot: XCUIElementSnapshot) -> String {
        if [.textField, .searchField].contains(snapshot.elementType) {
            // Typed text scrolls inside its field; only an empty field's placeholder must fit.
            // SwiftUI gives the placeholder as the label.
            let typed = snapshot.value as? String ?? ""
            guard typed.isEmpty else { return "" }
            return snapshot.placeholderValue.flatMap { $0.isEmpty ? nil : $0 } ?? snapshot.label
        }
        if [.staticText, .popUpButton].contains(snapshot.elementType), let value = snapshot.value as? String,
           !value.isEmpty { return value }
        if !snapshot.title.isEmpty { return snapshot.title }
        return snapshot.label
    }

    private static func collect(_ node: XCUIElementSnapshot, clip: CGRect, scrollFrames: [CGRect],
                                ancestorIDs: [String], into items: inout [Item]) {
        var clip = clip
        var scrolls = scrollFrames
        if node.elementType == .scrollView {
            clip = clip.intersection(node.frame)
            scrolls.append(node.frame)
        }
        if leafTypes.contains(node.elementType) {
            let visible = node.frame.intersection(clip)
            let named = !(text(of: node).isEmpty && node.identifier.isEmpty)
            if !visible.isNull, visible.width >= 2, visible.height >= 2, named,
               node.elementType != .image || !node.identifier.isEmpty || !node.label.isEmpty {
                items.append(Item(snapshot: node, visible: visible, scrollFrames: scrolls, ancestorIDs: ancestorIDs))
            }
        }
        for child in node.children {
            collect(child, clip: clip, scrollFrames: scrolls,
                    ancestorIDs: node.identifier.isEmpty ? ancestorIDs : ancestorIDs + [node.identifier], into: &items)
        }
    }

    enum Fit { case oneLine, wrapped, truncated, unknown }

    // 9 pt: the category badge on a Downloads row.
    private static let fontSizes: [CGFloat] = [9, 10, 11, 12, 13, 14, 15, 17, 20, 22, 24, 26, 28]
    private static let lineHeights: [CGFloat: CGFloat] = Dictionary(uniqueKeysWithValues: fontSizes.map {
        ($0, NSLayoutManager().defaultLineHeight(for: NSFont.systemFont(ofSize: $0)))
    })

    static func width(of text: String, size: CGFloat) -> CGFloat {
        NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: size)]).size().width
    }

    /// Controls: the title must fit at 11 pt (the smallest control font), whatever padding the
    /// control adds; a label far wider than the control (`iconControlRatio`) is an icon's or a
    /// tile's spoken description, not drawn text. Texts: the font sizes whose line height
    /// explains the frame height decide whether the label fits on one line, wraps, or is cut short.
    static func textFit(_ item: Item) -> Fit {
        let text = item.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !text.contains("\n") else { return .unknown }
        let frame = item.frame
        if controlTypes.contains(item.type) {
            // A long or comma-joined label is a row's spoken summary, not a drawn title; a control
            // smaller than `iconControl` is an icon whose label is only spoken. A text field is
            // never an icon: however narrow, its placeholder is drawn.
            let isField = [.textField, .searchField].contains(item.type)
            guard text.count <= 40, !listSeparators.contains(where: text.contains),
                  isField || frame.width > iconControl.width || frame.height > iconControl.height else { return .unknown }
            let needed = width(of: text, size: 11)
            guard needed > frame.width * widthTolerance else { return .oneLine }
            guard isField || needed <= frame.width * iconControlRatio else { return .unknown }
            return frame.height >= 2 * lineHeights[11]! + 4 ? .wrapped : .truncated
        }
        guard item.type == .staticText else { return .unknown }
        // Joined with a list separator: a caption and its value combined into one spoken
        // element, drawn as separate lines.
        guard !listSeparators.contains(where: text.contains) else { return .unknown }
        var sawOneLine = false, sawWrapped = false
        for size in fontSizes {
            let line = lineHeights[size]!
            let lines = (frame.height / line).rounded()
            guard lines >= 1, abs(frame.height - lines * line) <= 0.2 * line else { continue }
            let needed = width(of: text, size: size)
            if lines == 1 {
                if needed <= frame.width * widthTolerance { return .oneLine }
                sawOneLine = true
            } else if needed <= lines * frame.width * 1.15 {
                sawWrapped = true
            }
        }
        return sawWrapped ? .wrapped : sawOneLine ? .truncated : .unknown
    }
}

extension EmeraldCoreUITestsBase {
    /// Checks the window, then pages every tall scroll view down (at most `pages` stops) and
    /// checks again at each stop until the content stops moving, then scrolls back up.
    /// One snapshot per stop. Fails the test with every violation and the screen's name.
    func assertLayoutQuality(_ screen: String, exceptions: [String: Set<LayoutViolation.Kind>] = [:],
                             pages: Int = 5, file: StaticString = #filePath, line: UInt = #line) {
        let window = app.windows.firstMatch
        var found = Set<LayoutViolation>()
        var stop = 0
        var latest: XCUIElementSnapshot?
        /// The visible elements' names at this stop: unchanged after a scroll means the end.
        func check() -> Set<String>? {
            guard let snapshot = try? window.snapshot() else {
                XCTFail("\(screen): no window snapshot", file: file, line: line)
                return nil
            }
            latest = snapshot
            let new = LayoutQualityGate.violations(in: snapshot, window: snapshot.frame, exceptions: exceptions)
            // Kept only for a stop with a new defect, as it was then: a full run passes about a
            // hundred screens, and a screenshot of each costs time.
            if new.contains(where: { !found.contains($0) }) {
                let inventory = XCTAttachment(string: LayoutQualityGate.inventory(of: snapshot, window: snapshot.frame))
                inventory.name = "layout-items-\(screen)-\(stop)"
                inventory.lifetime = .keepAlways
                add(inventory)
                let shot = XCTAttachment(screenshot: window.screenshot())
                shot.name = "layout-shot-\(screen)-\(stop)"
                shot.lifetime = .keepAlways
                add(shot)
            }
            stop += 1
            found.formUnion(new)
            return LayoutQualityGate.visibleNames(in: snapshot, window: snapshot.frame)
        }
        // A screen can still be moving when the element a test waited for exists (a size badge
        // that wraps a sidebar row slides the rows below it): measure once it stands still.
        settle(window)
        var last = check()
        for scrollView in window.scrollViews.allElementsBoundByIndex {
            let frame = scrollView.frame
            let height = frame.height
            guard height > 120 else { continue }
            // Content on screen whole, or seen whole before (nothing moved then): no scroll to try.
            let node = latest.flatMap { LayoutQualityGate.scrollView(frame, identifier: scrollView.identifier, in: $0) }
            if let node, LayoutQualityGate.showsAll(node) { continue }
            let content = node.map(LayoutQualityGate.content(of:))
            if let content, wholeScrollContents.contains(content) { continue }
            // A screen's list under its open sheet: none of it shows, and its own stop paged it.
            guard scrollView.isHittable else { continue }
            var travelled: CGFloat = 0
            for _ in 0..<pages {
                scrollView.scroll(byDeltaX: 0, deltaY: -height * 0.8)
                let now = check()
                if now == last { break }
                last = now
                travelled += height * 0.8
            }
            // Back up by the way down and a page more: the top. XCTest plays a scroll at about
            // 5,000 pt a second, so the old 100,000 pt scroll took 20 s each time.
            if travelled > 0 {
                scrollView.scroll(byDeltaX: 0, deltaY: travelled + height)
                last = check()  // the next scroll view's first page is compared with this
            } else if let content {
                wholeScrollContents.insert(content)
            }
        }
        XCTAssertTrue(found.isEmpty, "\(screen): \(found.count) layout defect(s)\n"
                      + found.map(\.description).sorted().joined(separator: "\n"), file: file, line: line)
    }

    /// Until the window's items stop moving: two snapshots 0.1 s apart with the same items in the
    /// same places, a second at most.
    private func settle(_ window: XCUIElement) {
        guard var before = try? window.snapshot() else { return }
        let deadline = Date().addingTimeInterval(1)
        while Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            guard let now = try? window.snapshot() else { return }
            if LayoutQualityGate.visibleNames(in: now, window: now.frame)
                == LayoutQualityGate.visibleNames(in: before, window: before.frame) { return }
            before = now
        }
    }
}

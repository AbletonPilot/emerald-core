import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-19 — nineteenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-20 banner.
// They share a coherent topic — the Space Lens disk-usage
// treemap visualization feature surface:
//   - VM FlowState + view mode,
//   - Path component / folder name extraction,
//   - Bytes / count / percentage formatters,
//   - Treemap layout / worst-aspect calculation / cell colours /
//     cell visibility,
//   - Space Lens model construction,
//   - Sidebar routing, theme tokens, accessibility,
//   - Edge cases, search filter, breadcrumb logic,
//   - Folder row display, sorting, drill-down logic,
//   - View instantiation smoke tests.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-20: Space Lens Tests

// MARK: SpaceLensFlowStateTests

/// Tests for SpaceLensViewModel.FlowState enum equality and cases.
final class SpaceLensFlowStateTests: XCTestCase {

    func testIdleEquality() {
        XCTAssertEqual(SpaceLensViewModel.FlowState.idle, SpaceLensViewModel.FlowState.idle)
    }

    func testScanningEquality() {
        XCTAssertEqual(SpaceLensViewModel.FlowState.scanning, SpaceLensViewModel.FlowState.scanning)
    }

    func testLoadedEquality() {
        XCTAssertEqual(SpaceLensViewModel.FlowState.loaded, SpaceLensViewModel.FlowState.loaded)
    }

    func testErrorEquality() {
        XCTAssertEqual(SpaceLensViewModel.FlowState.error("fail"), SpaceLensViewModel.FlowState.error("fail"))
    }

    func testErrorInequalityDifferentMessages() {
        XCTAssertNotEqual(SpaceLensViewModel.FlowState.error("a"), SpaceLensViewModel.FlowState.error("b"))
    }

    func testIdleNotEqualScanning() {
        XCTAssertNotEqual(SpaceLensViewModel.FlowState.idle, SpaceLensViewModel.FlowState.scanning)
    }

    func testIdleNotEqualLoaded() {
        XCTAssertNotEqual(SpaceLensViewModel.FlowState.idle, SpaceLensViewModel.FlowState.loaded)
    }

    func testIdleNotEqualError() {
        XCTAssertNotEqual(SpaceLensViewModel.FlowState.idle, SpaceLensViewModel.FlowState.error("x"))
    }

    func testScanningNotEqualLoaded() {
        XCTAssertNotEqual(SpaceLensViewModel.FlowState.scanning, SpaceLensViewModel.FlowState.loaded)
    }

    func testLoadedNotEqualError() {
        XCTAssertNotEqual(SpaceLensViewModel.FlowState.loaded, SpaceLensViewModel.FlowState.error("x"))
    }
}

// MARK: SpaceLensViewModeTests

/// Tests for SpaceLensViewModel.ViewMode enum properties.
final class SpaceLensViewModeTests: XCTestCase {

    func testTreemapRawValue() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.treemap.rawValue, "Treemap")
    }

    func testListRawValue() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.list.rawValue, "List")
    }

    func testTreemapIcon() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.treemap.icon, "square.grid.2x2")
    }

    func testListIcon() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.list.icon, "list.bullet")
    }

    func testTreemapId() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.treemap.id, "Treemap")
    }

    func testListId() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.list.id, "List")
    }

    func testAllCasesCount() {
        XCTAssertEqual(SpaceLensViewModel.ViewMode.allCases.count, 2)
    }

    func testAllCasesContainsTreemap() {
        XCTAssertTrue(SpaceLensViewModel.ViewMode.allCases.contains(.treemap))
    }

    func testAllCasesContainsList() {
        XCTAssertTrue(SpaceLensViewModel.ViewMode.allCases.contains(.list))
    }
}

// MARK: SpaceLensPathComponentTests

/// Tests for SpaceLensViewModel.PathComponent identity and equality.
final class SpaceLensPathComponentTests: XCTestCase {

    func testEquality() {
        let a = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-home")
        let b = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-home")
        XCTAssertEqual(a, b)
    }

    func testInequalityByName() {
        let a = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-home")
        let b = SpaceLensViewModel.PathComponent(name: "Other", nodeID: "opaque-home")
        XCTAssertNotEqual(a, b)
    }

    func testInequalityByNodeID() {
        let a = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-a")
        let b = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-b")
        XCTAssertNotEqual(a, b)
    }

    func testSameOpaqueNodeHasStableIdentity() {
        let a = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-home")
        let b = SpaceLensViewModel.PathComponent(name: "Home", nodeID: "opaque-home")
        XCTAssertEqual(a.id, b.id)
    }

    func testNameStored() {
        let comp = SpaceLensViewModel.PathComponent(name: "Documents", nodeID: "opaque-documents")
        XCTAssertEqual(comp.name, "Documents")
    }

    func testOpaqueNodeStored() {
        let comp = SpaceLensViewModel.PathComponent(name: "Documents", nodeID: "opaque-documents")
        XCTAssertEqual(comp.id, "opaque-documents")
    }
}

// MARK: SpaceLensFolderNameTests

/// Tests for SpaceLensView.folderName(for:) helper.
final class SpaceLensFolderNameTests: XCTestCase {

    func testSimplePath() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/Users/test/Documents"), "Documents")
    }

    func testRootPath() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/"), "/")
    }

    func testNestedPath() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/a/b/c/d"), "d")
    }

    func testSingleComponent() {
        XCTAssertEqual(SpaceLensView.folderName(for: "myFolder"), "myFolder")
    }

    func testPathWithSpaces() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/Users/test/My Documents"), "My Documents")
    }

    func testHiddenFolder() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/Users/test/.cache"), ".cache")
    }

    func testTrailingSlash() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/Users/test/Documents/"), "Documents")
    }

    func testHomePath() {
        XCTAssertEqual(SpaceLensView.folderName(for: "/Users/testuser"), "testuser")
    }
}

// MARK: SpaceLensBytesFormatterTests

/// Tests for SpaceLensView.formatBytes(_:) helper.
final class SpaceLensBytesFormatterTests: XCTestCase {

    func testZeroBytes() {
        let result = SpaceLensView.formatBytes(0)
        XCTAssertTrue(result.contains("0") || result.contains("Zero"), "Got: \(result)")
    }

    func testOneKB() {
        // formattedBytes uses Finder units; 1024 B = "1 KB"
        let result = SpaceLensView.formatBytes(1_024)
        XCTAssertTrue(result.contains("KB") || result.contains("kB"), "Got: \(result)")
    }

    func testOneMB() {
        // 1_048_576 = 1024 * 1024 = 1 MB
        let result = SpaceLensView.formatBytes(1_048_576)
        XCTAssertTrue(result.contains("MB"), "Got: \(result)")
    }

    func testOneGB() {
        // 1_073_741_824 = 1024^3 = 1 GB
        let result = SpaceLensView.formatBytes(1_073_741_824)
        XCTAssertTrue(result.contains("GB"), "Got: \(result)")
    }

    func testOneTB() {
        // 1_099_511_627_776 = 1024^4 = 1 TB
        let result = SpaceLensView.formatBytes(1_099_511_627_776)
        XCTAssertTrue(result.contains("TB"), "Got: \(result)")
    }

    func testSmallBytes() {
        let result = SpaceLensView.formatBytes(512)
        XCTAssertFalse(result.isEmpty)
    }

    func testLargeValue() {
        let result = SpaceLensView.formatBytes(UInt64(Int64.max))
        XCTAssertFalse(result.isEmpty)
    }

    func testMaxUInt64Clamped() {
        let result = SpaceLensView.formatBytes(UInt64.max)
        XCTAssertFalse(result.isEmpty)
    }
}

// MARK: SpaceLensCountFormatterTests

/// Tests for SpaceLensView.formatCount(_:) helper.
final class SpaceLensCountFormatterTests: XCTestCase {

    func testZero() {
        XCTAssertEqual(SpaceLensView.formatCount(0), "0")
    }

    func testSmallNumber() {
        XCTAssertEqual(SpaceLensView.formatCount(42), "42")
    }

    func testThousands() {
        let result = SpaceLensView.formatCount(1_234)
        XCTAssertTrue(result.contains("1") && result.contains("234"), "Got: \(result)")
    }

    func testMillions() {
        let result = SpaceLensView.formatCount(1_234_567)
        XCTAssertTrue(result.contains("1"), "Got: \(result)")
    }

    func testHundred() {
        XCTAssertEqual(SpaceLensView.formatCount(100), "100")
    }

    func testOne() {
        XCTAssertEqual(SpaceLensView.formatCount(1), "1")
    }

    func testLargeValue() {
        let result = SpaceLensView.formatCount(999_999_999)
        XCTAssertFalse(result.isEmpty)
    }
}

// MARK: SpaceLensPercentageTests

/// Tests for SpaceLensView.percentage(of:in:) helper.
final class SpaceLensPercentageTests: XCTestCase {

    func testHalfIsPercent50() {
        XCTAssertEqual(SpaceLensView.percentage(of: 50, in: 100), 50.0, accuracy: 0.001)
    }

    func testFullIs100() {
        XCTAssertEqual(SpaceLensView.percentage(of: 100, in: 100), 100.0, accuracy: 0.001)
    }

    func testZeroPartIsZero() {
        XCTAssertEqual(SpaceLensView.percentage(of: 0, in: 100), 0.0, accuracy: 0.001)
    }

    func testZeroTotalIsZero() {
        XCTAssertEqual(SpaceLensView.percentage(of: 50, in: 0), 0.0, accuracy: 0.001)
    }

    func testSmallFraction() {
        XCTAssertEqual(SpaceLensView.percentage(of: 1, in: 1000), 0.1, accuracy: 0.001)
    }

    func testLargeValues() {
        let pct = SpaceLensView.percentage(of: 500_000_000, in: 1_000_000_000)
        XCTAssertEqual(pct, 50.0, accuracy: 0.001)
    }

    func testQuarterIs25() {
        XCTAssertEqual(SpaceLensView.percentage(of: 25, in: 100), 25.0, accuracy: 0.001)
    }

    func testThreeQuartersIs75() {
        XCTAssertEqual(SpaceLensView.percentage(of: 75, in: 100), 75.0, accuracy: 0.001)
    }
}

// MARK: SpaceLensTreemapLayoutTests

/// Tests for the squarified treemap layout algorithm.
final class SpaceLensTreemapLayoutTests: XCTestCase {

    private func makeEntry(path: String, size: UInt64) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(fixturePath: path, size: size, fileCount: 10, folderCount: 2, depth: 1)
    }

    func testEmptyEntriesReturnsEmpty() {
        let result = TreemapLayout.compute(entries: [], in: CGRect(x: 0, y: 0, width: 400, height: 300))
        XCTAssertTrue(result.isEmpty)
    }

    func testSingleEntryFillsEntireBounds() {
        let entries = [makeEntry(path: "/test", size: 1000)]
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].rect.origin.x, 0, accuracy: 0.01)
        XCTAssertEqual(result[0].rect.origin.y, 0, accuracy: 0.01)
        XCTAssertEqual(result[0].rect.width, 400, accuracy: 0.01)
        XCTAssertEqual(result[0].rect.height, 300, accuracy: 0.01)
    }

    func testTwoEntriesProduceTwoRects() {
        let entries = [
            makeEntry(path: "/a", size: 600),
            makeEntry(path: "/b", size: 400),
        ]
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        XCTAssertEqual(result.count, 2)
    }

    func testTotalAreaEqualsAvailableArea() {
        let entries = [
            makeEntry(path: "/a", size: 500),
            makeEntry(path: "/b", size: 300),
            makeEntry(path: "/c", size: 200),
        ]
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        let totalArea = result.reduce(0.0) { $0 + Double($1.rect.width * $1.rect.height) }
        let expectedArea = Double(bounds.width * bounds.height)
        XCTAssertEqual(totalArea, expectedArea, accuracy: 1.0)
    }

    func testAreaProportionalToSize() {
        let entries = [
            makeEntry(path: "/big", size: 800),
            makeEntry(path: "/small", size: 200),
        ]
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        let bigArea = Double(result[0].rect.width * result[0].rect.height)
        let smallArea = Double(result[1].rect.width * result[1].rect.height)
        XCTAssertGreaterThan(bigArea, smallArea)
    }

    func testNoOverlap() {
        let entries = [
            makeEntry(path: "/a", size: 500),
            makeEntry(path: "/b", size: 300),
            makeEntry(path: "/c", size: 200),
        ]
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        for i in 0..<result.count {
            for j in (i + 1)..<result.count {
                let r1 = result[i].rect.insetBy(dx: 0.5, dy: 0.5)
                let r2 = result[j].rect.insetBy(dx: 0.5, dy: 0.5)
                let intersection = r1.intersection(r2)
                XCTAssertTrue(intersection.isNull || intersection.width < 1 || intersection.height < 1,
                             "Rects \(i) and \(j) overlap significantly")
            }
        }
    }

    func testAllRectsWithinBounds() {
        let entries = (0..<10).map { makeEntry(path: "/item\($0)", size: UInt64.random(in: 100...1000)) }
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        for item in result {
            XCTAssertGreaterThanOrEqual(item.rect.minX, -0.01)
            XCTAssertGreaterThanOrEqual(item.rect.minY, -0.01)
            XCTAssertLessThanOrEqual(item.rect.maxX, bounds.maxX + 0.01)
            XCTAssertLessThanOrEqual(item.rect.maxY, bounds.maxY + 0.01)
        }
    }

    func testZeroSizeBoundsReturnsEmpty() {
        let entries = [makeEntry(path: "/test", size: 1000)]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 0, height: 0))
        XCTAssertTrue(result.isEmpty)
    }

    func testAllZeroSizesReturnsEmpty() {
        let entries = [
            makeEntry(path: "/a", size: 0),
            makeEntry(path: "/b", size: 0),
        ]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 400, height: 300))
        XCTAssertTrue(result.isEmpty)
    }

    func testSortedByDescendingSize() {
        let entries = [
            makeEntry(path: "/small", size: 100),
            makeEntry(path: "/medium", size: 500),
            makeEntry(path: "/large", size: 1000),
        ]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 400, height: 300))

        XCTAssertEqual(result[0].entry.displayName, "large")
        XCTAssertEqual(result.count, 3)
    }

    func testManyEntriesProducesCorrectCount() {
        let entries = (0..<20).map { makeEntry(path: "/item\($0)", size: UInt64($0 + 1) * 100) }
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 800, height: 600))
        XCTAssertEqual(result.count, 20)
    }

    func testSquareBoundsLayout() {
        let entries = [
            makeEntry(path: "/a", size: 500),
            makeEntry(path: "/b", size: 500),
        ]
        let bounds = CGRect(x: 0, y: 0, width: 300, height: 300)
        let result = TreemapLayout.compute(entries: entries, in: bounds)
        XCTAssertEqual(result.count, 2)

        let totalArea = result.reduce(0.0) { $0 + Double($1.rect.width * $1.rect.height) }
        XCTAssertEqual(totalArea, 90000, accuracy: 1.0)
    }

    func testNonZeroOriginBounds() {
        let entries = [makeEntry(path: "/test", size: 1000)]
        let bounds = CGRect(x: 50, y: 100, width: 200, height: 150)
        let result = TreemapLayout.compute(entries: entries, in: bounds)

        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].rect.minX, 50, accuracy: 0.01)
        XCTAssertEqual(result[0].rect.minY, 100, accuracy: 0.01)
    }

    func testPositiveWidthAndHeight() {
        let entries = (0..<5).map { makeEntry(path: "/item\($0)", size: UInt64($0 + 1) * 200) }
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 400, height: 300))

        for item in result {
            XCTAssertGreaterThan(item.rect.width, 0)
            XCTAssertGreaterThan(item.rect.height, 0)
        }
    }
}

// MARK: SpaceLensWorstAspectTests

/// Tests for TreemapLayout.worstAspect computation.
final class SpaceLensWorstAspectTests: XCTestCase {

    private func makeEntry(path: String, size: UInt64) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(fixturePath: path, size: size, fileCount: 0, folderCount: 0, depth: 1)
    }

    func testSingleItemSquareAspect() {
        let row = [(entry: makeEntry(path: "/a", size: 100), area: 100.0)]
        let aspect = TreemapLayout.worstAspect(row, sideLength: 10.0)
        XCTAssertEqual(aspect, 1.0, accuracy: 0.001)
    }

    func testEmptyRowReturnsInfinity() {
        let row: [(entry: FfiDiskUsageEntry, area: Double)] = []
        let aspect = TreemapLayout.worstAspect(row, sideLength: 10.0)
        XCTAssertTrue(aspect.isInfinite)
    }

    func testZeroSideLengthReturnsInfinity() {
        let row = [(entry: makeEntry(path: "/a", size: 100), area: 100.0)]
        let aspect = TreemapLayout.worstAspect(row, sideLength: 0.0)
        XCTAssertTrue(aspect.isInfinite)
    }

    func testEqualItemsLowAspect() {
        let row = [
            (entry: makeEntry(path: "/a", size: 100), area: 50.0),
            (entry: makeEntry(path: "/b", size: 100), area: 50.0),
        ]
        let aspect = TreemapLayout.worstAspect(row, sideLength: 10.0)
        XCTAssertLessThan(aspect, 5.0)
    }

    func testVerySkeweItemsHighAspect() {
        let row = [
            (entry: makeEntry(path: "/big", size: 1000), area: 990.0),
            (entry: makeEntry(path: "/tiny", size: 1), area: 10.0),
        ]
        let aspect = TreemapLayout.worstAspect(row, sideLength: 10.0)
        XCTAssertGreaterThan(aspect, 1.0)
    }

    func testAspectAlwaysAtLeastOne() {
        let row = [(entry: makeEntry(path: "/a", size: 500), area: 200.0)]
        let aspect = TreemapLayout.worstAspect(row, sideLength: 20.0)
        XCTAssertGreaterThanOrEqual(aspect, 1.0)
    }
}

// MARK: SpaceLensTreemapColorsTests

/// Tests for TreemapView.cellColors palette.
final class SpaceLensTreemapColorsTests: XCTestCase {

    func testColorCountIsEight() {
        XCTAssertEqual(TreemapView.cellColors.count, 8)
    }

    func testFirstColorIsBlue() {
        let color = TreemapView.cellColors[0]
        XCTAssertNotNil(color)
    }

    func testSecondColorIsGreen() {
        let color = TreemapView.cellColors[1]
        XCTAssertNotNil(color)
    }

    func testAllColorsNotNil() {
        for color in TreemapView.cellColors {
            XCTAssertNotNil(color)
        }
    }

    func testColorCycling() {
        let index = 10
        let color = TreemapView.cellColors[index % TreemapView.cellColors.count]
        XCTAssertEqual(color, TreemapView.cellColors[2])
    }

    func testColorCyclingLargeIndex() {
        let index = 100
        let color = TreemapView.cellColors[index % TreemapView.cellColors.count]
        XCTAssertEqual(color, TreemapView.cellColors[4])
    }
}

// MARK: SpaceLensCellVisibilityTests

/// Tests for TreemapCell adaptive text visibility based on rect dimensions.
final class SpaceLensCellVisibilityTests: XCTestCase {

    func testLargeCellShowsFullText() {
        let rect = CGRect(x: 0, y: 0, width: 120, height: 80)
        XCTAssertTrue(rect.width > 60 && rect.height > 40, "Should show name")
        XCTAssertTrue(rect.width > 80 && rect.height > 55, "Should show size")
        XCTAssertTrue(rect.width > 100 && rect.height > 70, "Should show percentage")
    }

    func testMediumCellShowsNameAndSize() {
        let rect = CGRect(x: 0, y: 0, width: 90, height: 58)
        XCTAssertTrue(rect.width > 60 && rect.height > 40, "Should show name")
        XCTAssertTrue(rect.width > 80 && rect.height > 55, "Should show size")
        XCTAssertFalse(rect.width > 100 && rect.height > 70, "Should not show percentage")
    }

    func testSmallCellShowsNameOnly() {
        let rect = CGRect(x: 0, y: 0, width: 70, height: 45)
        XCTAssertTrue(rect.width > 60 && rect.height > 40, "Should show name")
        XCTAssertFalse(rect.width > 80 && rect.height > 55, "Should not show size")
    }

    func testTinyCellShowsAbbreviation() {
        let rect = CGRect(x: 0, y: 0, width: 40, height: 25)
        XCTAssertFalse(rect.width > 60 && rect.height > 40, "Should not show full name")
        XCTAssertTrue(rect.width > 30 && rect.height > 20, "Should show abbreviation")
    }

    func testVeryTinyCellShowsNothing() {
        let rect = CGRect(x: 0, y: 0, width: 20, height: 15)
        XCTAssertFalse(rect.width > 30 && rect.height > 20, "Should show nothing")
    }

    func testWideButShortCell() {
        let rect = CGRect(x: 0, y: 0, width: 200, height: 30)
        XCTAssertFalse(rect.width > 60 && rect.height > 40, "Height too small for name")
        XCTAssertTrue(rect.width > 30 && rect.height > 20, "Should show abbreviation")
    }

    func testNarrowButTallCell() {
        let rect = CGRect(x: 0, y: 0, width: 25, height: 200)
        XCTAssertFalse(rect.width > 60 && rect.height > 40, "Width too small for name")
        XCTAssertFalse(rect.width > 30 && rect.height > 20, "Width too small for abbreviation")
    }
}

// MARK: SpaceLensModelTests

/// Tests for FfiDiskUsageEntry and FfiDiskAnalysisResult model properties.
final class SpaceLensModelTests: XCTestCase {

    func testEntryPublishesOnlySafeLabelAndOpaqueNode() {
        let entry = FfiDiskUsageEntry(fixturePath: "/Users/test", size: 1000, fileCount: 5, folderCount: 3, depth: 0)
        XCTAssertEqual(entry.displayName, "test")
        XCTAssertEqual(entry.locationLabel, "Selected Folder")
        XCTAssertEqual(entry.nodeId.count, 48)
    }

    func testEntrySizeStored() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 4096, fileCount: 1, folderCount: 0, depth: 1)
        XCTAssertEqual(entry.size, 4096)
    }

    func testEntryFileCountStored() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 1000, fileCount: 42, folderCount: 0, depth: 1)
        XCTAssertEqual(entry.fileCount, 42)
    }

    func testEntryFolderCountStored() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 1000, fileCount: 0, folderCount: 7, depth: 1)
        XCTAssertEqual(entry.folderCount, 7)
    }

    func testEntryDepthStored() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 1000, fileCount: 0, folderCount: 0, depth: 2)
        XCTAssertEqual(entry.depth, 2)
    }

    func testResultTotalSize() {
        let result = FfiDiskAnalysisResult(entries: [], totalSize: 1_000_000, totalFiles: 100, totalFolders: 20)
        XCTAssertEqual(result.totalSize, 1_000_000)
    }

    func testResultTotalFiles() {
        let result = FfiDiskAnalysisResult(entries: [], totalSize: 0, totalFiles: 500, totalFolders: 0)
        XCTAssertEqual(result.totalFiles, 500)
    }

    func testResultTotalFolders() {
        let result = FfiDiskAnalysisResult(entries: [], totalSize: 0, totalFiles: 0, totalFolders: 35)
        XCTAssertEqual(result.totalFolders, 35)
    }

    func testResultEmptyEntries() {
        let result = FfiDiskAnalysisResult(entries: [], totalSize: 0, totalFiles: 0, totalFolders: 0)
        XCTAssertTrue(result.entries.isEmpty)
    }

    func testResultWithEntries() {
        let entries = [
            FfiDiskUsageEntry(fixturePath: "/a", size: 100, fileCount: 1, folderCount: 0, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/b", size: 200, fileCount: 2, folderCount: 1, depth: 1),
        ]
        let result = FfiDiskAnalysisResult(entries: entries, totalSize: 300, totalFiles: 3, totalFolders: 1)
        XCTAssertEqual(result.entries.count, 2)
    }

    func testEntryDepthFiltering() {
        let entries = [
            FfiDiskUsageEntry(fixturePath: "/root", size: 1000, fileCount: 10, folderCount: 5, depth: 0),
            FfiDiskUsageEntry(fixturePath: "/root/a", size: 600, fileCount: 6, folderCount: 2, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/root/b", size: 400, fileCount: 4, folderCount: 3, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/root/a/sub", size: 200, fileCount: 2, folderCount: 0, depth: 2),
        ]
        let directChildren = entries.filter { $0.depth == 1 }
        XCTAssertEqual(directChildren.count, 2)
    }
}

// MARK: SpaceLensNavigationRoutingTests

/// Tests for ContentView routing of .spaceLens to SpaceLensView.
final class SpaceLensNavigationRoutingTests: XCTestCase {

    func testSpaceLensInFilesGroup() {
        XCTAssertEqual(SidebarSection.spaceLens.group, .files)
    }

    func testSpaceLensIcon() {
        XCTAssertEqual(SidebarSection.spaceLens.icon, "chart.pie.fill")
    }

    func testSpaceLensRawValue() {
        XCTAssertEqual(SidebarSection.spaceLens.rawValue, "Space Lens")
    }

    func testSpaceLensInAllSections() {
        let allSections = SidebarSection.allCases
        XCTAssertTrue(allSections.contains(.spaceLens))
    }

    func testSpaceLensViewInstantiates() {
        let view = SpaceLensView()
        XCTAssertNotNil(view)
    }

    @MainActor
    func testSpaceLensViewBody() {
        let body = SpaceLensView()
            .environment(AppState())
        let renderedImage = ImageRenderer(
            content: body.frame(width: 1_080, height: 720)
        ).cgImage
        XCTAssertNotNil(body)
        XCTAssertNotNil(renderedImage)
    }
}

// MARK: SpaceLensThemeTests

/// Tests for Theme integration with Space Lens.
final class SpaceLensThemeTests: XCTestCase {

    func testFilesThemeColorExists() {
        let color = Theme.files
        XCTAssertNotNil(color)
    }

    func testSurfaceSecondaryExists() {
        let color = Theme.surfaceSecondary
        XCTAssertNotNil(color)
    }

    func testFilesThemeIsGreen() {
        XCTAssertNotNil(Theme.files, "Theme.files should be soft green")
    }
}

// MARK: SpaceLensAccessibilityTests

/// Tests for accessibility labels and hints in Space Lens components.
final class SpaceLensAccessibilityTests: XCTestCase {

    func testFolderNameForAccessibility() {
        let name = SpaceLensView.folderName(for: "/Users/test/Documents")
        XCTAssertEqual(name, "Documents")
        XCTAssertFalse(name.isEmpty)
    }

    func testFormatBytesForAccessibility() {
        let bytes = SpaceLensView.formatBytes(1_500_000)
        XCTAssertFalse(bytes.isEmpty)
    }

    func testPercentageForAccessibility() {
        let pct = SpaceLensView.percentage(of: 50, in: 200)
        XCTAssertEqual(pct, 25.0, accuracy: 0.001)
    }

    func testFormatPercentageString() {
        let pct = SpaceLensView.percentage(of: 333, in: 1000)
        let str = String(format: "%.1f percent", pct)
        XCTAssertEqual(str, "33.3 percent")
    }

    func testFormatCountForAccessibility() {
        let count = SpaceLensView.formatCount(1_234)
        XCTAssertFalse(count.isEmpty)
    }
}

// MARK: SpaceLensEdgeCaseTests

/// Edge case tests for Space Lens functionality.
final class SpaceLensEdgeCaseTests: XCTestCase {

    private func makeEntry(path: String, size: UInt64) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(fixturePath: path, size: size, fileCount: 0, folderCount: 0, depth: 1)
    }

    func testTreemapWithSingleHugeEntry() {
        let entries = [makeEntry(path: "/huge", size: UInt64.max / 2)]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 400, height: 300))
        XCTAssertEqual(result.count, 1)
    }

    func testTreemapWithManySmallEntries() {
        let entries = (0..<100).map { makeEntry(path: "/item\($0)", size: 1) }
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 400, height: 300))
        XCTAssertEqual(result.count, 100)
    }

    func testTreemapWithOneZeroSizeEntry() {
        let entries = [
            makeEntry(path: "/normal", size: 1000),
            makeEntry(path: "/empty", size: 0),
        ]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 400, height: 300))
        XCTAssertEqual(result.count, 2)
    }

    func testPercentageZeroOfZero() {
        XCTAssertEqual(SpaceLensView.percentage(of: 0, in: 0), 0.0)
    }

    func testFolderNameEmptyString() {
        let name = SpaceLensView.folderName(for: "")
        XCTAssertEqual(name, "")
    }

    func testFormatBytesMaxSafe() {
        let result = SpaceLensView.formatBytes(UInt64(Int64.max))
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatCountMaxUInt64() {
        let result = SpaceLensView.formatCount(UInt64.max)
        XCTAssertFalse(result.isEmpty)
    }

    func testTinyBoundsLayout() {
        let entries = [makeEntry(path: "/a", size: 100)]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].rect.width, 1, accuracy: 0.01)
        XCTAssertEqual(result[0].rect.height, 1, accuracy: 0.01)
    }

    func testNegativeBoundsHandled() {
        // CGRect normalizes negative width/height, so layout still works
        let entries = [makeEntry(path: "/a", size: 100)]
        let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: -10, height: -10))
        // CGRect with negative dims is normalized; just ensure no crash
        XCTAssertNotNil(result)
    }

    func testDepthFilteringWithMixedDepths() {
        let entries = [
            FfiDiskUsageEntry(fixturePath: "/root", size: 1000, fileCount: 10, folderCount: 3, depth: 0),
            FfiDiskUsageEntry(fixturePath: "/root/a", size: 500, fileCount: 5, folderCount: 1, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/root/b", size: 300, fileCount: 3, folderCount: 1, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/root/c", size: 200, fileCount: 2, folderCount: 1, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/root/a/sub1", size: 250, fileCount: 2, folderCount: 0, depth: 2),
            FfiDiskUsageEntry(fixturePath: "/root/a/sub2", size: 250, fileCount: 3, folderCount: 0, depth: 2),
        ]
        let depth1 = entries.filter { $0.depth == 1 }
        XCTAssertEqual(depth1.count, 3)
        let depth2 = entries.filter { $0.depth == 2 }
        XCTAssertEqual(depth2.count, 2)
    }
}

// MARK: SpaceLensSearchFilterTests

/// Tests for search/filter logic in Space Lens entries.
final class SpaceLensSearchFilterTests: XCTestCase {

    private let testEntries = [
        FfiDiskUsageEntry(fixturePath: "/Users/test/Documents", size: 500, fileCount: 10, folderCount: 2, depth: 1),
        FfiDiskUsageEntry(fixturePath: "/Users/test/Downloads", size: 300, fileCount: 5, folderCount: 1, depth: 1),
        FfiDiskUsageEntry(fixturePath: "/Users/test/Library", size: 800, fileCount: 20, folderCount: 5, depth: 1),
        FfiDiskUsageEntry(fixturePath: "/Users/test/.cache", size: 200, fileCount: 8, folderCount: 0, depth: 1),
    ]

    private func filtered(_ search: String) -> [FfiDiskUsageEntry] {
        if search.isEmpty { return testEntries }
        return testEntries.filter {
            $0.displayName.localizedCaseInsensitiveContains(search)
        }
    }

    func testEmptySearchReturnsAll() {
        XCTAssertEqual(filtered("").count, 4)
    }

    func testExactNameMatch() {
        XCTAssertEqual(filtered("Documents").count, 1)
    }

    func testCaseInsensitiveMatch() {
        XCTAssertEqual(filtered("documents").count, 1)
    }

    func testPartialMatch() {
        XCTAssertEqual(filtered("Do").count, 2)  // Documents + Downloads
    }

    func testNoMatch() {
        XCTAssertEqual(filtered("ZZZ").count, 0)
    }

    func testHiddenFolderSearch() {
        XCTAssertEqual(filtered(".cache").count, 1)
    }

    func testLibrarySearch() {
        XCTAssertEqual(filtered("Lib").count, 1)
    }
}

// MARK: SpaceLensBreadcrumbLogicTests

/// Tests for breadcrumb path navigation logic.
final class SpaceLensBreadcrumbLogicTests: XCTestCase {

    func testInitialBreadcrumb() {
        let crumbs = [SpaceLensViewModel.PathComponent(name: "testuser", nodeID: "/Users/testuser")]
        XCTAssertEqual(crumbs.count, 1)
        XCTAssertEqual(crumbs[0].name, "testuser")
    }

    func testDrillDownAddsBreadcrumb() {
        var crumbs = [SpaceLensViewModel.PathComponent(name: "testuser", nodeID: "/Users/testuser")]
        crumbs.append(SpaceLensViewModel.PathComponent(name: "Documents", nodeID: "/Users/testuser/Documents"))
        XCTAssertEqual(crumbs.count, 2)
        XCTAssertEqual(crumbs[1].name, "Documents")
    }

    func testNavigateBackRemovesLast() {
        var crumbs = [
            SpaceLensViewModel.PathComponent(name: "testuser", nodeID: "/Users/testuser"),
            SpaceLensViewModel.PathComponent(name: "Documents", nodeID: "/Users/testuser/Documents"),
            SpaceLensViewModel.PathComponent(name: "Work", nodeID: "/Users/testuser/Documents/Work"),
        ]
        crumbs.removeLast()
        XCTAssertEqual(crumbs.count, 2)
        XCTAssertEqual(crumbs.last?.name, "Documents")
    }

    func testNavigateToBreadcrumbTruncates() {
        var crumbs = [
            SpaceLensViewModel.PathComponent(name: "Home", nodeID: "/Users/test"),
            SpaceLensViewModel.PathComponent(name: "Docs", nodeID: "/Users/test/Documents"),
            SpaceLensViewModel.PathComponent(name: "Work", nodeID: "/Users/test/Documents/Work"),
        ]
        let targetIndex = 0
        crumbs = Array(crumbs.prefix(targetIndex + 1))
        XCTAssertEqual(crumbs.count, 1)
        XCTAssertEqual(crumbs[0].name, "Home")
    }

    func testNavigateToLastBreadcrumbNoOp() {
        let crumbs = [
            SpaceLensViewModel.PathComponent(name: "Home", nodeID: "/Users/test"),
            SpaceLensViewModel.PathComponent(name: "Docs", nodeID: "/Users/test/Documents"),
        ]
        let index = crumbs.count - 1
        // Should not navigate when tapping current (last) breadcrumb
        XCTAssertEqual(index, 1)
        XCTAssertFalse(index < crumbs.count - 1)
    }

    func testDeepNavigation() {
        var crumbs: [SpaceLensViewModel.PathComponent] = []
        let paths = ["/a", "/a/b", "/a/b/c", "/a/b/c/d", "/a/b/c/d/e"]
        for (i, path) in paths.enumerated() {
            crumbs.append(SpaceLensViewModel.PathComponent(name: "level\(i)", nodeID: path))
        }
        XCTAssertEqual(crumbs.count, 5)
        XCTAssertEqual(crumbs.last?.id, "/a/b/c/d/e")
    }

    func testCannotGoBackFromRoot() {
        let crumbs = [SpaceLensViewModel.PathComponent(name: "Home", nodeID: "/Users/test")]
        XCTAssertEqual(crumbs.count, 1)
        XCTAssertFalse(crumbs.count > 1, "Should not allow navigating back from root")
    }
}

// MARK: SpaceLensFolderRowDisplayTests

/// Tests for FolderRow display logic.
final class SpaceLensFolderRowDisplayTests: XCTestCase {

    func testIsFolderWithFolderCount() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test/folder", size: 1000, fileCount: 5, folderCount: 3, depth: 1)
        XCTAssertTrue(entry.folderCount > 0)
    }

    func testIsFolderWithMultipleFiles() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test/folder", size: 1000, fileCount: 10, folderCount: 0, depth: 1)
        XCTAssertTrue(entry.fileCount > 1)
    }

    func testIsSingleFile() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test/file.txt", size: 100, fileCount: 1, folderCount: 0, depth: 1)
        XCTAssertEqual(entry.folderCount, 0)
        XCTAssertFalse(entry.fileCount > 1)
    }

    func testPercentageBarValue() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 250, fileCount: 0, folderCount: 0, depth: 1)
        let parentSize: UInt64 = 1000
        let pct = SpaceLensView.percentage(of: entry.size, in: parentSize)
        XCTAssertEqual(pct, 25.0, accuracy: 0.001)
    }

    func testPercentageBarClamping() {
        let pct = SpaceLensView.percentage(of: 1000, in: 1000)
        XCTAssertEqual(pct / 100.0, 1.0, accuracy: 0.001)
    }

    func testSizeFormatInRow() {
        let sizeText = SpaceLensView.formatBytes(1_500_000)
        XCTAssertTrue(sizeText.contains("MB") || sizeText.contains("1"), "Got: \(sizeText)")
    }

    func testNameExtractionInRow() {
        let name = SpaceLensView.folderName(for: "/Users/test/Very Long Folder Name")
        XCTAssertEqual(name, "Very Long Folder Name")
    }
}

// MARK: SpaceLensSortingTests

/// Tests for entry sorting behavior.
final class SpaceLensSortingTests: XCTestCase {

    func testSortByDescendingSize() {
        let entries = [
            FfiDiskUsageEntry(fixturePath: "/small", size: 100, fileCount: 0, folderCount: 0, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/large", size: 1000, fileCount: 0, folderCount: 0, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/medium", size: 500, fileCount: 0, folderCount: 0, depth: 1),
        ]
        let sorted = entries.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted[0].displayName, "large")
        XCTAssertEqual(sorted[1].displayName, "medium")
        XCTAssertEqual(sorted[2].displayName, "small")
    }

    func testEqualSizesStableSort() {
        let entries = [
            FfiDiskUsageEntry(fixturePath: "/a", size: 100, fileCount: 0, folderCount: 0, depth: 1),
            FfiDiskUsageEntry(fixturePath: "/b", size: 100, fileCount: 0, folderCount: 0, depth: 1),
        ]
        let sorted = entries.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 2)
    }

    func testSortPreservesAllEntries() {
        let entries = (0..<10).map {
            FfiDiskUsageEntry(fixturePath: "/item\($0)", size: UInt64($0) * 100, fileCount: 0, folderCount: 0, depth: 1)
        }
        let sorted = entries.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, entries.count)
    }
}

// MARK: SpaceLensDrillDownLogicTests

/// Tests for drill-down eligibility logic.
final class SpaceLensDrillDownLogicTests: XCTestCase {

    func testCanDrillDownIntoFolder() {
        let entry = FfiDiskUsageEntry(fixturePath: "/folder", size: 1000, fileCount: 5, folderCount: 3, depth: 1)
        XCTAssertTrue(entry.folderCount > 0 || entry.fileCount > 1)
    }

    func testCanDrillDownIntoFolderWithOnlyFiles() {
        let entry = FfiDiskUsageEntry(fixturePath: "/folder", size: 1000, fileCount: 10, folderCount: 0, depth: 1)
        XCTAssertTrue(entry.folderCount > 0 || entry.fileCount > 1)
    }

    func testCannotDrillDownIntoSingleFile() {
        let entry = FfiDiskUsageEntry(fixturePath: "/file.txt", size: 100, fileCount: 1, folderCount: 0, depth: 1)
        XCTAssertFalse(entry.folderCount > 0 || entry.fileCount > 1)
    }

    func testCannotDrillDownIntoEmptyEntry() {
        let entry = FfiDiskUsageEntry(fixturePath: "/empty", size: 0, fileCount: 0, folderCount: 0, depth: 1)
        XCTAssertFalse(entry.folderCount > 0 || entry.fileCount > 1)
    }

    func testDrillDownUsesOpaqueNodeIdentity() {
        let entry = FfiDiskUsageEntry(fixturePath: "/Users/test/Documents", size: 1000, fileCount: 5, folderCount: 2, depth: 1)
        XCTAssertEqual(entry.displayName, "Documents")
        XCTAssertEqual(entry.nodeId.count, 48)
    }
}

// MARK: SpaceLensViewInstantiationTests

/// Tests for SpaceLensView and subview instantiation.
final class SpaceLensViewInstantiationTests: XCTestCase {

    func testSpaceLensViewCreation() {
        let view = SpaceLensView()
        XCTAssertNotNil(view)
    }

    @MainActor
    func testSpaceLensViewBodyType() {
        let body = SpaceLensView()
            .environment(AppState())
        let renderedImage = ImageRenderer(
            content: body.frame(width: 1_080, height: 720)
        ).cgImage
        XCTAssertNotNil(body)
        XCTAssertNotNil(renderedImage)
    }

    func testTreemapCellCreation() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 100, fileCount: 1, folderCount: 0, depth: 1)
        let cell = TreemapCell(
            entry: entry,
            rect: CGRect(x: 0, y: 0, width: 100, height: 80),
            color: .blue,
            totalSize: 1000,
            isHovered: false
        )
        XCTAssertNotNil(cell)
    }

    func testTreemapCellHoveredState() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test", size: 100, fileCount: 1, folderCount: 0, depth: 1)
        let cell = TreemapCell(
            entry: entry,
            rect: CGRect(x: 0, y: 0, width: 100, height: 80),
            color: .blue,
            totalSize: 1000,
            isHovered: true
        )
        XCTAssertNotNil(cell)
    }

    func testFolderRowCreation() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test/folder", size: 500, fileCount: 5, folderCount: 2, depth: 1)
        let row = FolderRow(
            entry: entry,
            parentSize: 1000,
            isHighlighted: false,
            isSelected: false,
            onHighlight: { _ in },
            onToggleSelection: {},
            onDrillDown: {},
            onAction: { _ in }
        )
        XCTAssertNotNil(row)
    }

    func testFolderRowCarriesOnlyClosedInspectionActions() {
        let entry = FfiDiskUsageEntry(fixturePath: "/test/file", size: 1, fileCount: 1, folderCount: 0, depth: 1)
        let row = FolderRow(
            entry: entry,
            parentSize: 1,
            isHighlighted: false,
            isSelected: false,
            onHighlight: { _ in },
            onToggleSelection: {},
            onDrillDown: {},
            onAction: { _ in }
        )

        XCTAssertNotNil(row)
        XCTAssertEqual(StorageEntryContextAction.allCases, [.quickLook, .revealInFinder, .exclude])
    }
}

// MARK: - Storage descendant folder totals

@MainActor
final class StorageFolderCountTests: XCTestCase {
    func testEmptyWorkspaceHasNoFolders() {
        XCTAssertEqual(StorageWorkspacePresentation(visibleEntries: []).totalFolders, 0)
    }

    func testFilesOnlyDoNotCountTheCurrentRoot() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [
            entry("Note", kind: .file, files: 1, size: 512),
            entry("Data", kind: .file, files: 1, size: 1_024),
        ])
        XCTAssertEqual(presentation.totalFolders, 0)
        XCTAssertEqual(presentation.totalFiles, 2)
        XCTAssertEqual(presentation.totalSize, 1_536)
    }

    func testEmptyFolderCountsItself() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [entry("Empty")])
        XCTAssertEqual(presentation.totalFolders, 1)
        XCTAssertEqual(presentation.totalFiles, 0)
    }

    func testSingleFileFolderCountsItself() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [entry("Single", files: 1, size: 512)])
        XCTAssertEqual(presentation.totalFolders, 1)
        XCTAssertEqual(presentation.totalFiles, 1)
    }

    func testNestedFolderCountsItselfAndDescendantsWithoutChangingBytesOrFiles() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [
            entry("Child", folders: 1, files: 4, size: 4_608),
            entry("Note", kind: .file, files: 1, size: 512),
            entry("Data", kind: .file, files: 1, size: 1_024),
        ])
        XCTAssertEqual(presentation.totalFolders, 2)
        XCTAssertEqual(presentation.totalFiles, 6)
        XCTAssertEqual(presentation.totalSize, 6_144)
        XCTAssertEqual(presentation.itemCount, 3)
        XCTAssertEqual(presentation.categorySummaries, [
            FfiStorageCategorySummary(category: .other, bytes: 6_144, fileCount: 6),
        ])
    }

    func testSiblingFoldersEachCountThemselvesAndTheirDescendants() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [
            entry("Nested", folders: 2), entry("Empty"),
            entry("Single", files: 1), entry("Note", kind: .file, files: 1),
        ])
        XCTAssertEqual(presentation.totalFolders, 5)
    }

    func testCategoryAndSearchFiltersOnlyCountVisibleSubtrees() {
        let viewModel = SpaceLensViewModel(engine: MockEmeraldEngine())
        viewModel.currentEntries = [
            entry("Report archive", folders: 2, files: 3, size: 4_096, category: .documents),
            entry("Other documents", folders: 5, category: .documents),
            entry("Report movies", folders: 8, category: .video),
        ]
        viewModel.selectedCategory = .documents
        viewModel.searchText = "report"
        let presentation = StorageWorkspacePresentation(visibleEntries: viewModel.visibleEntries)
        XCTAssertEqual(presentation.entries.map(\.displayName), ["Report archive"])
        XCTAssertEqual(presentation.totalFolders, 3)
        XCTAssertEqual(presentation.totalSize, 4_096)
        XCTAssertEqual(presentation.totalFiles, 3)
        XCTAssertEqual(presentation.categorySummaries, [
            FfiStorageCategorySummary(category: .documents, bytes: 4_096, fileCount: 3),
        ])
        viewModel.searchText = "no matching entry"
        XCTAssertEqual(StorageWorkspacePresentation(visibleEntries: viewModel.visibleEntries).totalFolders, 0)
    }

    func testAddingFolderItselfSaturatesAtMaximum() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [entry("Maximum", folders: .max)])
        XCTAssertEqual(presentation.totalFolders, UInt64.max)
    }

    func testSummingFolderSubtreesSaturatesAtMaximum() {
        let presentation = StorageWorkspacePresentation(visibleEntries: [
            entry("Almost maximum", folders: UInt64.max - 1), entry("Empty"),
        ])
        XCTAssertEqual(presentation.totalFolders, UInt64.max)
    }

    private func entry(
        _ name: String,
        kind: FfiStorageEntryKind = .folder,
        folders: UInt64 = 0,
        files: UInt64 = 0,
        size: UInt64 = 0,
        category: FfiStorageCategory = .other
    ) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(
            nodeId: name, displayName: name, locationLabel: "Selected Folder",
            size: size, fileCount: files, folderCount: folders, depth: 1,
            kind: kind, category: category, removable: true, sharedContent: nil
        )
    }
}

// MARK: - Task 8 Storage presentation contracts

@MainActor
final class StorageSharedWorkspaceLayoutTests: XCTestCase {
    func testSharedResultsKeepExplanationAndPaneInsideAvailableHeight() async throws {
        try await assertWorkspaceFits(shared: true)
    }

    func testOrdinaryResultsKeepPaneInsideAvailableHeight() async throws {
        try await assertWorkspaceFits(shared: false)
    }

    private func assertWorkspaceFits(shared: Bool) async throws {
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map {
            NSAccessibility.Attribute(rawValue: $0)
        }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        defer {
            for (attribute, value) in zip(attributes, previous) {
                NSApp.accessibilitySetValue(value, forAttribute: attribute)
            }
        }
        let entry = FfiDiskUsageEntry(nodeId: "shared-layout", displayName: "Shared file",
            locationLabel: "Selected Folder", size: 2_048, fileCount: 1, folderCount: 0,
            depth: 1, kind: .file, category: .other, removable: true,
            sharedContent: shared ? FfiStorageSharedContent(contentSize: 2_048, hardLinkCount: 1) : nil)
        // A width below the split pane minimum guarantees the switchable branch.
        for size in [NSSize(width: 700, height: 300), NSSize(width: 840, height: 360),
                     NSSize(width: 1020, height: 440)] {
            for mode in SpaceLensViewModel.ViewMode.allCases {
                let view = StorageResultsSplitView(entries: [entry], totalSize: 2_048,
                    highlightedNodeID: .constant(nil), selectedNodeIDs: [],
                    viewMode: .constant(mode), onToggleSelection: { _ in },
                    onDrillDown: { _ in }, onAction: { _, _ in })
                let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                    styleMask: [.titled, .closable], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                let hosting = NSHostingView(rootView: view)
                window.contentView = hosting
                window.makeKeyAndOrderFront(nil)
                defer { window.close() }
                hosting.layoutSubtreeIfNeeded()
                try await Task.sleep(for: .milliseconds(150))
                XCTAssertLessThanOrEqual(hosting.fittingSize.height, size.height,
                    "Intrinsic workspace height must not force the containing app beyond its viewport: \(hosting.fittingSize)")
                let available = window.convertToScreen(NSRect(origin: .zero, size: size))
                let all = elements(hosting)
                let ids = all.compactMap { attribute($0, "accessibilityIdentifier") as? String }
                XCTAssertTrue(ids.contains("storage.map.item") || ids.contains("storage.list.item"))
                XCTAssertEqual(ids.contains("storage.sharing.summary"), shared)
                if size.width == 700 {
                    XCTAssertTrue(ids.contains("storage.view.map"))
                    XCTAssertTrue(ids.contains("storage.view.list"))
                    XCTAssertEqual(ids.contains("storage.map.item"), mode == .treemap)
                    XCTAssertEqual(ids.contains("storage.list.item"), mode == .list)
                }
                for node in all {
                    let id = attribute(node, "accessibilityIdentifier") as? String ?? ""
                    guard ["storage.sharing.summary", "storage.view.map", "storage.view.list",
                           "storage.map.item", "storage.list.item"].contains(id) else { continue }
                    let selector = NSSelectorFromString("accessibilityFrame")
                    typealias Getter = @convention(c) (AnyObject, Selector) -> CGRect
                    let frame = unsafeBitCast(node.method(for: selector), to: Getter.self)(node, selector)
                    XCTAssertGreaterThan(frame.width, 10, id)
                    XCTAssertGreaterThan(frame.height, 10, id)
                    XCTAssertTrue(available.insetBy(dx: -1, dy: -1).contains(frame),
                        "\(id) \(frame) exceeds requested \(available), shared=\(shared), mode=\(mode)")
                }
            }
        }
    }

    private func attribute(_ object: NSObject, _ name: String) -> Any? {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector)?.takeUnretainedValue()
    }

    private func elements(_ object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 24 else { return [] }
        return [object] + (attribute(object, "accessibilityChildren") as? [NSObject] ?? [])
            .flatMap { elements($0, depth: depth + 1) }
    }
}

final class StorageGrantChangeInvalidationTests: XCTestCase {
    private func grant(_ id: String, _ state: AccessState = .granted) -> FolderAccessGrant {
        FolderAccessGrant(id: id, displayName: "Fixture", state: state)
    }

    func testNewlyAddedGrantForTheStartedScanDoesNotInvalidateIt() {
        // Choosing a first folder saves the grant, then starts its scan before SwiftUI
        // delivers the grant-list change; that addition is not a change to the scan.
        XCTAssertFalse(SpaceLensView.grantChangeInvalidatesReview(
            grantID: "new", old: [], new: [grant("new")]))
    }

    func testRevokedOrChangedActiveGrantStillInvalidates() {
        XCTAssertTrue(SpaceLensView.grantChangeInvalidatesReview(
            grantID: "a", old: [grant("a")], new: []))
        XCTAssertTrue(SpaceLensView.grantChangeInvalidatesReview(
            grantID: "a", old: [grant("a")], new: [grant("a", .staleBookmark)]))
    }

    func testUnrelatedGrantChangesDoNotInvalidate() {
        XCTAssertFalse(SpaceLensView.grantChangeInvalidatesReview(
            grantID: "a", old: [grant("a")], new: [grant("a"), grant("b")]))
    }
}

@MainActor
final class StorageHardLinkPresentationTests: XCTestCase {
    func testFolderLabelShowsLocalContentSize() {
        let row = StorageRowPresentation(entry: entry("Folder", size: 1_024, content: 3_072, kind: .folder))
        XCTAssertEqual(row.accessibilityLabel, "Folder, 3 KB, category Other")
    }

    func testAliasLabelDoesNotChangeWithContribution() {
        let first = StorageRowPresentation(entry: entry("Shared", size: 2_048, content: 2_048))
        let alias = StorageRowPresentation(entry: entry("Shared", size: 0, content: 2_048))
        XCTAssertEqual(first.accessibilityLabel, alias.accessibilityLabel)
    }

    func testMapDoesNotAssignAreaToZeroContributionAlias() {
        let items = TreemapLayout.compute(entries: [
            entry("Original", size: 2_048, content: 2_048),
            entry("Alias", size: 0, content: 2_048)
        ], in: CGRect(x: 0, y: 0, width: 200, height: 100))
        XCTAssertEqual(items.map(\.entry.nodeId), ["Original"])
        XCTAssertEqual(items.first?.rect, CGRect(x: 0, y: 0, width: 200, height: 100))
    }

    func testMapUsesContributionNotContent() {
        let items = TreemapLayout.compute(entries: [
            entry("Shared folder", size: 1_024, content: 3_072),
            entry("Original", size: 2_048, content: nil)
        ], in: CGRect(x: 0, y: 0, width: 300, height: 100))
        let shared = items.first { $0.entry.nodeId == "Shared folder" }!
        XCTAssertEqual(shared.rect.width * shared.rect.height, 10_000, accuracy: 0.01)
    }

    func testOrdinaryEntryKeepsItsSizeAndSelectionState() {
        let row = StorageRowPresentation(entry: entry("Ordinary", size: 1_024, content: nil))
        XCTAssertEqual(row.accessibilityLabel, "Ordinary, 1 KB, category Other")
        XCTAssertEqual(row.accessibilityValue(isSelected: false), "Not selected")
    }

    func testListSortsByDisplayedContentSize() async {
        let vm = await model(entries: [
            entry("Shared folder", size: 1_024, content: 3_072),
            entry("Ordinary", size: 2_048, content: nil)
        ])
        XCTAssertEqual(vm.visibleEntries.map(\.nodeId), ["Shared folder", "Ordinary"])
        XCTAssertEqual(vm.totalSizeOfCurrent, 3_072)
    }

    func testZeroContributionAliasRemainsSelectableWithLogicalReviewBytes() async {
        let vm = await model(entries: [
            entry("Original", size: 2_048, content: 2_048),
            entry("Alias", size: 0, content: 2_048)
        ])
        XCTAssertEqual(vm.visibleEntries.count, 2)
        XCTAssertEqual(vm.totalSizeOfCurrent, 2_048)
        vm.toggleSelection("Alias")
        XCTAssertEqual(vm.selectedBytes, 2_048)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        XCTAssertEqual(vm.reviewPresentation?.totalBytes, 2_048)
        XCTAssertEqual(vm.reviewPresentation?.items.map(\.nodeId), ["Alias"])
    }

    func testSharingExplainsContributionWithoutChangingSelectionValue() {
        let row = StorageRowPresentation(entry: entry("Alias", size: 0, content: 2_048))
        XCTAssertEqual(row.sharingLabel, "Shared files")
        XCTAssertEqual(row.contributionLabel, "Counted in total: 0 bytes")
        XCTAssertTrue(row.accessibilityHint.contains("Shared files"))
        XCTAssertTrue(row.accessibilityHint.contains("Counted in total: 0 bytes"))
        XCTAssertEqual(row.accessibilityValue(isSelected: false), "Not selected")
    }

    func testOrdinaryEntryDoesNotShowSharingInformation() {
        let row = StorageRowPresentation(entry: entry("Ordinary", size: 1_024, content: nil))
        XCTAssertNil(row.sharingLabel)
        XCTAssertNil(row.contributionLabel)
        XCTAssertNil(row.helpText)
    }

    private func entry(_ name: String, size: UInt64, content: UInt64?,
        kind: FfiStorageEntryKind = .file) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(nodeId: name, displayName: name, locationLabel: "Selected Folder",
            size: size, fileCount: 1, folderCount: 0, depth: 1, kind: kind,
            category: .other, removable: true,
            sharedContent: content.map { FfiStorageSharedContent(contentSize: $0, hardLinkCount: 1) })
    }

    private func model(entries: [FfiDiskUsageEntry]) async -> SpaceLensViewModel {
        let mock = MockEmeraldEngine()
        mock.enqueueAnalyzeDisk(result: .success(FfiDiskAnalysisResult(
            currentNodeId: "root", currentLabel: "Selected Folder", reviewId: "review",
            entries: entries, totalSize: entries.reduce(0) { $0 + $1.size },
            totalFiles: UInt64(entries.count), totalFolders: 0, categorySummaries: [],
            coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [],
                reviewedEntries: UInt64(entries.count), unavailableEntries: 0, skippedEntries: 0))))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "shared-grant")
        return vm
    }
}

@MainActor
final class SpaceLensTests: XCTestCase {

    func testStorageRouteUsesStorageProductName() {
        XCTAssertEqual(SidebarSection.spaceLens.productName, "Storage")
        XCTAssertEqual(SidebarSection.spaceLens.localizedName, "Storage")
        XCTAssertEqual(SidebarSection.spaceLens.rawValue, "Space Lens", "The stable route ID must not change")
    }

    func testStoragePreflightExplainsScopeSafetyWorkflowAndAccessTruth() {
        let viewModel = SpaceLensViewModel()

        let noGrant = viewModel.preflightConfiguration(
            accessState: .notRequested,
            selectedFolderName: nil
        )
        XCTAssertEqual(noGrant.accessibilityPrefix, "storage")
        XCTAssertEqual(noGrant.scopeItems.map(\.id), ["selectedFolder", "inventory", "workspace"])
        XCTAssertEqual(noGrant.safetyItems.map(\.id), ["scanOnly", "explicitSelection", "trashRecovery"])
        XCTAssertEqual(noGrant.workflowSteps.map(\.id), ["choose", "explore", "review"])
        XCTAssertEqual(noGrant.statusTitle, "Choose a folder")
        XCTAssertEqual(noGrant.statusDetail, "No folder selected")
        XCTAssertEqual(noGrant.scopeItems.first?.detail, "No folder selected")
        XCTAssertTrue(noGrant.safetyItems.allSatisfy { $0.tone == .neutral })

        let granted = viewModel.preflightConfiguration(
            accessState: .granted,
            selectedFolderName: "Projects"
        )
        XCTAssertEqual(granted.statusTitle, "Ready to scan")
        XCTAssertEqual(granted.statusDetail, "Projects")
        XCTAssertEqual(granted.scopeItems.first?.detail, "Projects")

        let stale = viewModel.preflightConfiguration(
            accessState: .staleBookmark,
            selectedFolderName: "Projects"
        )
        XCTAssertEqual(stale.statusTitle, "Choose the folder again")
        XCTAssertEqual(stale.statusDetail, "Permission for this folder has expired. Choose it again.")
        XCTAssertEqual(stale.scopeItems.first?.tone, .warning)
    }

    func testResultsSplitViewReceivesOneSharedSelectionBinding() throws {
        var highlightedNodeID: String? = "opaque-a"
        let split = StorageResultsSplitView(
            entries: [],
            totalSize: 0,
            highlightedNodeID: Binding(
                get: { highlightedNodeID },
                set: { highlightedNodeID = $0 }
            ),
            selectedNodeIDs: ["opaque-a"],
            viewMode: .constant(.treemap),
            onToggleSelection: { _ in },
            onDrillDown: { _ in },
            onAction: { _, _ in }
        )

        let labels = Mirror(reflecting: split).children.compactMap(\.label)
        XCTAssertEqual(labels.filter { $0 == "_highlightedNodeID" }.count, 1)
        XCTAssertEqual(labels.filter { $0 == "selectedNodeIDs" }.count, 1)
        XCTAssertFalse(
            try source(named: "SpaceLensComponents.swift").contains("@State private var isHovered"),
            "Rows must project the shared ViewModel highlight instead of owning a second hover highlight"
        )
    }

    func testSelectionBarIsHiddenForEmptySelection() {
        let model = StorageSelectionPresentation(selectedCount: 0, selectedBytes: 0)

        XCTAssertFalse(model.isVisible)
        XCTAssertEqual(
            model.primaryActionTitle,
            String(localized: "storage.reviewAndTrash", defaultValue: "Review & Trash")
        )
    }

    func testPartialCoverageBannerListsTypedReasons() {
        let coverage = FfiStorageCoverage(
            terminal: .partial,
            issueReasons: [.permissionDenied, .identityChanged],
            reviewedEntries: 14,
            unavailableEntries: 2,
            skippedEntries: 1
        )

        let model = StorageCoveragePresentation(coverage: coverage)

        XCTAssertTrue(model.isVisible)
        XCTAssertFalse(model.claimsCompleteCoverage)
        XCTAssertEqual(model.issueReasons, [.permissionDenied, .identityChanged])
        XCTAssertEqual(model.reasonLabels, ["Permission denied", "Item changed during scan"])
    }

    func testProtectedRowsHaveNoSelectionControl() {
        let model = StorageRowPresentation(entry: makeEntry(removable: false))

        XCTAssertFalse(model.showsSelectionControl)
        XCTAssertFalse(model.protectionReason.isEmpty)
    }

    func testNarrowLayoutPreservesSelectedIDs() {
        let selected: Set<String> = ["opaque-a", "opaque-b"]
        let model = StorageResultsPresentation(selectedNodeIDs: selected)

        XCTAssertEqual(model.selectedNodeIDs(in: .normal), selected)
        XCTAssertEqual(model.selectedNodeIDs(in: .narrow(.treemap)), selected)
        XCTAssertEqual(model.selectedNodeIDs(in: .narrow(.list)), selected)
    }

    func testFolderRowAndContextMenusContainNoDirectDeleteContract() throws {
        let components = try source(named: "SpaceLensComponents.swift")
        let split = try source(named: "StorageResultsSplitView.swift")
        let combined = components + split

        XCTAssertFalse(combined.contains("onDelete"))
        XCTAssertFalse(combined.contains("deletionMode"))
        XCTAssertFalse(combined.contains("Delete Permanently"))
        XCTAssertFalse(combined.contains("role: .destructive"))
    }

    func testNormalWidthContractContainsMapAndList() throws {
        let source = try source(named: "StorageResultsSplitView.swift")
        let normalWidth = try XCTUnwrap(source.range(of: "private var normalWidthWorkspace"))
        let narrow = try XCTUnwrap(source.range(of: "private var narrowWorkspace"))
        let body = source[normalWidth.lowerBound..<narrow.lowerBound]

        XCTAssertTrue(body.contains("TreemapView("))
        XCTAssertTrue(body.contains("StorageEntryList("))
        XCTAssertEqual(StorageResultsLayout.normal.panes, [.map, .list])
    }

    func testTreemapSelectionControlTogglesExactlyOnceWithoutDrilling() {
        let entry = makeEntry(label: "Projects", kind: .folder, removable: true)
        var toggledNodeIDs: [String] = []
        var drilledNodeIDs: [String] = []
        let interaction = StorageEntryInteraction(
            entry: entry,
            onToggleSelection: { toggledNodeIDs.append($0) },
            onDrillDown: { drilledNodeIDs.append($0.nodeId) },
            onHighlight: { _ in }
        )

        interaction.activateSelectionControl()

        XCTAssertEqual(toggledNodeIDs, [entry.nodeId])
        XCTAssertTrue(drilledNodeIDs.isEmpty)
    }

    func testFilteredWorkspaceDerivesTotalsAndCategoriesFromVisibleEntries() {
        let document = makeEntry(
            label: "Quarterly Report",
            size: 4_096,
            category: .documents,
            removable: true
        )
        let video = makeEntry(
            nodeID: String(repeating: "cd", count: 24),
            label: "Launch Movie",
            size: 8_192,
            category: .video,
            removable: true
        )
        let viewModel = SpaceLensViewModel(engine: MockEmeraldEngine())
        viewModel.currentEntries = [document, video]
        viewModel.selectedCategory = .documents
        viewModel.searchText = "report"

        let presentation = StorageWorkspacePresentation(visibleEntries: viewModel.visibleEntries)

        XCTAssertEqual(presentation.entries.map(\.nodeId), [document.nodeId])
        XCTAssertEqual(presentation.totalSize, 4_096)
        XCTAssertEqual(presentation.totalFiles, 1)
        XCTAssertEqual(presentation.totalFolders, 0)
        XCTAssertEqual(
            presentation.categorySummaries,
            [FfiStorageCategorySummary(category: .documents, bytes: 4_096, fileCount: 1)]
        )
    }

    func testKeyboardFocusProjectsIntoSharedHighlightedNode() {
        let entry = makeEntry(label: "Keyboard item", removable: true)
        var highlightedNodeID: String?
        let interaction = StorageEntryInteraction(
            entry: entry,
            onToggleSelection: { _ in },
            onDrillDown: { _ in },
            onHighlight: { highlightedNodeID = $0 }
        )

        interaction.keyboardFocusChanged(true)
        XCTAssertEqual(highlightedNodeID, entry.nodeId)
        interaction.keyboardFocusChanged(false)
        XCTAssertNil(highlightedNodeID)
    }

    /// Counts read short enough for one line in any language: every digit under 10,000, the
    /// short form above it.
    func testStorageRowCountsAreShort() {
        XCTAssertEqual(StorageRowPresentation.compactCount(9_412), "9,412")
        XCTAssertEqual(StorageRowPresentation.compactCount(693_101), "693K")
        XCTAssertEqual(StorageRowPresentation.compactCount(1_204_377), "1.2M")
        XCTAssertNil(StorageRowPresentation(entry: makeEntry(removable: true)).protectionBadge)
        XCTAssertEqual(StorageRowPresentation(entry: makeEntry(removable: false)).protectionBadge, "Protected")
    }

    func testProtectedTreemapPresentationShowsReasonAndNoSelection() {
        let presentation = StorageRowPresentation(entry: makeEntry(removable: false))

        XCTAssertFalse(presentation.showsSelectionControl)
        XCTAssertEqual(presentation.visibleProtectionReason, presentation.protectionReason)
        XCTAssertEqual(presentation.helpText, presentation.protectionReason)
        XCTAssertEqual(presentation.accessibilityReason, presentation.protectionReason)
        XCTAssertNil(presentation.selectionAccessibilityLabel)
    }

    private func makeEntry(
        nodeID: String = String(repeating: "ab", count: 24),
        label: String = "Protected item",
        size: UInt64 = 1_024,
        kind: FfiStorageEntryKind = .file,
        category: FfiStorageCategory = .documents,
        removable: Bool
    ) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(
            nodeId: nodeID,
            displayName: label,
            locationLabel: "Selected Folder",
            size: size,
            fileCount: kind == .file ? 1 : 0,
            folderCount: kind == .folder ? 1 : 0,
            depth: 1,
            kind: kind,
            category: category,
            removable: removable, sharedContent: nil
        )
    }

    private func source(named fileName: String) throws -> String {
        let url = SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Files")
            .appendingPathComponent(fileName)
        return try String(contentsOf: url, encoding: .utf8)
    }
}

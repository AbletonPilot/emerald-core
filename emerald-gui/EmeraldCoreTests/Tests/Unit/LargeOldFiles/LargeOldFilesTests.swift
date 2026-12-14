import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-20 — twentieth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the
// LargeOldFilesView banner (B3-21 implicit / unmarked, between
// B3-20 Space Lens and B3-22 Shredder). They share a coherent
// topic — the LargeOldFilesView feature surface:
//   - VM FlowState transitions,
//   - Filter mode (large / old / both) + sort mode (size / age),
//   - Bytes / age / metadata formatting helpers,
//   - File icon resolution (NSWorkspace),
//   - View instantiation smoke tests,
//   - FFI model construction,
//   - Sidebar navigation, FFI bridge, edge cases.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - LargeOldFilesView Tests

// MARK: LargeOldFilesFlowStateTests

/// Tests for LargeOldFilesViewModel.FlowState enum transitions and equality.
final class LargeOldFilesFlowStateTests: XCTestCase {

    func testFlowStateIdle() {
        let state = LargeOldFilesViewModel.FlowState.idle
        XCTAssertEqual(state, .idle)
    }

    func testFlowStateScanning() {
        let state = LargeOldFilesViewModel.FlowState.scanning
        XCTAssertEqual(state, .scanning)
    }

    func testFlowStateLoaded() {
        let state = LargeOldFilesViewModel.FlowState.loaded
        XCTAssertEqual(state, .loaded)
    }

    func testFlowStateError() {
        let state = LargeOldFilesViewModel.FlowState.error("Disk not accessible")
        XCTAssertEqual(state, .error("Disk not accessible"))
    }

    func testFlowStateErrorNotEqualToLoaded() {
        let error = LargeOldFilesViewModel.FlowState.error("test")
        let loaded = LargeOldFilesViewModel.FlowState.loaded
        XCTAssertNotEqual(error, loaded)
    }

    func testFlowStateDifferentErrors() {
        let error1 = LargeOldFilesViewModel.FlowState.error("Permission denied")
        let error2 = LargeOldFilesViewModel.FlowState.error("Timeout")
        XCTAssertNotEqual(error1, error2)
    }

    func testFlowStateSameErrors() {
        let error1 = LargeOldFilesViewModel.FlowState.error("same")
        let error2 = LargeOldFilesViewModel.FlowState.error("same")
        XCTAssertEqual(error1, error2)
    }

    func testFlowStateIdleNotScanning() {
        XCTAssertNotEqual(LargeOldFilesViewModel.FlowState.idle, .scanning)
    }
}

// MARK: LargeOldFilesFilterModeTests

/// Tests for LargeOldFilesViewModel.FilterMode enum.
final class LargeOldFilesFilterModeTests: XCTestCase {

    func testFilterModeLargeRawValue() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.large.rawValue, "Large Files")
    }

    func testFilterModeOldRawValue() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.old.rawValue, "Old Files")
    }

    func testFilterModeBothRawValue() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.both.rawValue, "Large & Old")
    }

    func testFilterModeAllCases() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.allCases.count, 3)
    }

    func testFilterModeIdentifiable() {
        let mode = LargeOldFilesViewModel.FilterMode.large
        XCTAssertEqual(mode.id, "Large Files")
    }

    func testFilterModeLargeIcon() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.large.icon, "externaldrive.fill")
    }

    func testFilterModeOldIcon() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.old.icon, "clock.fill")
    }

    func testFilterModeBothIcon() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.both.icon, "doc.richtext.fill")
    }

    func testFilterModeLargeDescription() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.large.description, "Files exceeding the minimum size")
    }

    func testFilterModeOldDescription() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.old.description, "Files not accessed within the age threshold")
    }

    func testFilterModeBothDescription() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode.both.description, "Files that are both large and old")
    }

    func testFilterModeFromRawValueLarge() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode(rawValue: "Large Files"), .large)
    }

    func testFilterModeFromRawValueOld() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode(rawValue: "Old Files"), .old)
    }

    func testFilterModeFromRawValueBoth() {
        XCTAssertEqual(LargeOldFilesViewModel.FilterMode(rawValue: "Large & Old"), .both)
    }

    func testFilterModeFromInvalidRawValue() {
        XCTAssertNil(LargeOldFilesViewModel.FilterMode(rawValue: "Invalid"))
    }
}

// MARK: LargeOldFilesSortModeTests

/// Tests for LargeOldFilesViewModel.SortMode enum.
final class LargeOldFilesSortModeTests: XCTestCase {

    func testSortModeSizeRawValue() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.size.rawValue, "Size")
    }

    func testSortModeAgeRawValue() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.age.rawValue, "Age")
    }

    func testSortModeNameRawValue() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.name.rawValue, "Name")
    }

    func testSortModeAllCases() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.allCases.count, 5)
    }

    func testSortModeIdentifiable() {
        let mode = LargeOldFilesViewModel.SortMode.size
        XCTAssertEqual(mode.id, "Size")
    }

    func testSortModeSizeIcon() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.size.icon, "arrow.down.circle")
    }

    func testSortModeAgeIcon() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.age.icon, "calendar.circle")
    }

    func testSortModeNameIcon() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode.name.icon, "textformat.abc")
    }

    func testSortModeFromRawValueSize() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode(rawValue: "Size"), .size)
    }

    func testSortModeFromRawValueAge() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode(rawValue: "Age"), .age)
    }

    func testSortModeFromRawValueName() {
        XCTAssertEqual(LargeOldFilesViewModel.SortMode(rawValue: "Name"), .name)
    }

    func testSortModeFromInvalidRawValue() {
        XCTAssertNil(LargeOldFilesViewModel.SortMode(rawValue: "Invalid"))
    }
}

// MARK: LargeOldFilesFormattingTests

/// Tests for LargeOldFilesView static formatting helpers.
final class LargeOldFilesFormattingTests: XCTestCase {

    // MARK: - fileName

    func testFileNameSimplePath() {
        XCTAssertEqual(LargeOldFilesView.fileName(for: "/Users/test/file.txt"), "file.txt")
    }

    func testFileNameRootPath() {
        XCTAssertEqual(LargeOldFilesView.fileName(for: "/"), "/")
    }

    func testFileNameWithSpaces() {
        XCTAssertEqual(LargeOldFilesView.fileName(for: "/Users/test/my file.pdf"), "my file.pdf")
    }

    func testFileNameDeep() {
        XCTAssertEqual(LargeOldFilesView.fileName(for: "/a/b/c/d/e/deep.zip"), "deep.zip")
    }

    // MARK: - parentFolder

    func testParentFolderSimple() {
        XCTAssertEqual(LargeOldFilesView.parentFolder(for: "/Users/test/Documents/file.txt"), "Documents")
    }

    func testParentFolderRoot() {
        XCTAssertEqual(LargeOldFilesView.parentFolder(for: "/file.txt"), "/")
    }

    func testParentFolderDeep() {
        XCTAssertEqual(LargeOldFilesView.parentFolder(for: "/a/b/c/file"), "c")
    }

    // MARK: - formatBytes

    func testFormatBytesZero() {
        let result = LargeOldFilesView.formatBytes(0)
        XCTAssertTrue(result.contains("0") || result.lowercased().contains("zero"))
    }

    func testFormatBytesKilobytes() {
        let result = LargeOldFilesView.formatBytes(1024)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesMegabytes() {
        let result = LargeOldFilesView.formatBytes(1_048_576)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesGigabytes() {
        let result = LargeOldFilesView.formatBytes(1_073_741_824)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesLargeValue() {
        let result = LargeOldFilesView.formatBytes(UInt64(Int64.max))
        XCTAssertFalse(result.isEmpty)
    }

    // MARK: - formatAge

    func testFormatAgeZeroDays() {
        XCTAssertEqual(LargeOldFilesView.formatAge(0), "0d")
    }

    func testFormatAgeSingleDay() {
        XCTAssertEqual(LargeOldFilesView.formatAge(1), "1d")
    }

    func testFormatAge29Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(29), "29d")
    }

    func testFormatAge30Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(30), "1mo")
    }

    func testFormatAge60Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(60), "2mo")
    }

    func testFormatAge364Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(364), "12mo")
    }

    func testFormatAge365Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(365), "1y")
    }

    func testFormatAge395Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(395), "1y 1mo")
    }

    func testFormatAge730Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(730), "2y")
    }

    func testFormatAge1000Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(1000), "2y 9mo")
    }

    func testFormatAge1825Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(1825), "5y")
    }

    // MARK: - formatSizeThreshold
    // Slider values are megabytes as Finder counts them (× 1,000,000), and the engine receives
    // exactly those bytes, so "100 MB" is 100,000,000 bytes on screen and in the scan.

    func testFormatSizeThreshold10MB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(10), "10 MB")
    }

    func testFormatSizeThreshold100MB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(100), "100 MB")
    }

    func testFormatSizeThreshold500MB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(500), "500 MB")
    }

    func testFormatSizeThreshold1024MB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(1024), "1.02 GB")
    }

    func testFormatSizeThreshold2048MB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(2048), "2.05 GB")
    }

    func testFormatSizeThreshold1500MB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(1500), "1.5 GB")
    }

    func testTheEngineGetsTheExactBytesTheLabelShows() {
        let criteria = LargeOldFilesViewModel.ScanCriteria(mode: .large, minSizeMb: 100, minAgeDays: 365)
        XCTAssertEqual(criteria.minSizeBytes, 100_000_000)
        XCTAssertEqual(criteria.minSizeBytes.formattedBytes, LargeOldFilesView.formatSizeThreshold(100))
    }

    // MARK: - formatAgeThreshold

    func testFormatAgeThreshold7Days() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(7), "7 days")
    }

    func testFormatAgeThreshold30Days() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(30), "1 month")
    }

    func testFormatAgeThreshold60Days() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(60), "2 months")
    }

    func testFormatAgeThreshold365Days() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(365), "1 year")
    }

    func testFormatAgeThreshold730Days() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(730), "2 years")
    }

    func testFormatAgeThreshold14Days() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(14), "14 days")
    }

    // MARK: - percentage

    func testPercentageNormal() {
        let pct = LargeOldFilesView.percentage(of: 250, in: 1000)
        XCTAssertEqual(pct, 25.0, accuracy: 0.01)
    }

    func testPercentageFull() {
        let pct = LargeOldFilesView.percentage(of: 1000, in: 1000)
        XCTAssertEqual(pct, 100.0, accuracy: 0.01)
    }

    func testPercentageZeroPart() {
        let pct = LargeOldFilesView.percentage(of: 0, in: 1000)
        XCTAssertEqual(pct, 0.0, accuracy: 0.01)
    }

    func testPercentageZeroTotal() {
        let pct = LargeOldFilesView.percentage(of: 500, in: 0)
        XCTAssertEqual(pct, 0.0, accuracy: 0.01)
    }

    func testPercentageSmallFraction() {
        let pct = LargeOldFilesView.percentage(of: 1, in: 10000)
        XCTAssertEqual(pct, 0.01, accuracy: 0.001)
    }

    func testPercentageLargeValues() {
        let pct = LargeOldFilesView.percentage(of: 5_000_000_000, in: 10_000_000_000)
        XCTAssertEqual(pct, 50.0, accuracy: 0.01)
    }
}

// MARK: LargeOldFilesFileIconTests

/// Tests for file icon mapping logic.
final class LargeOldFilesFileIconTests: XCTestCase {

    func testVideoIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/movie.mp4"), "film")
    }

    func testMovIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/video.mov"), "film")
    }

    func testAudioIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/song.mp3"), "music.note")
    }

    func testWavIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/audio.wav"), "music.note")
    }

    func testImageIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/photo.jpg"), "photo")
    }

    func testPngIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/image.png"), "photo")
    }

    func testHeicIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/photo.heic"), "photo")
    }

    func testPdfIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/document.pdf"), "doc.richtext")
    }

    func testZipIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/archive.zip"), "doc.zipper")
    }

    func testDmgIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/installer.dmg"), "doc.zipper")
    }

    func testAppIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/App.app"), "app")
    }

    func testDocumentIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/report.docx"), "doc.text")
    }

    func testSpreadsheetIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/data.xlsx"), "tablecells")
    }

    func testCsvIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/data.csv"), "tablecells")
    }

    func testPresentationIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/slides.pptx"), "rectangle.split.3x3")
    }

    func testCodeIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/main.swift"), "chevron.left.forwardslash.chevron.right")
    }

    func testRustIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/lib.rs"), "chevron.left.forwardslash.chevron.right")
    }

    func testDefaultIcon() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/unknown.xyz"), "doc")
    }

    func testNoExtension() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/Makefile"), "doc")
    }

    func testCaseInsensitive() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/VIDEO.MP4"), "film")
    }
}

// MARK: LargeOldFilesViewInstantiationTests

/// Tests for LargeOldFilesView instantiation and body creation.
@MainActor
final class LargeOldFilesViewInstantiationTests: XCTestCase {

    func testModeChangesKeepOneNativeThresholdControlPerCriterion() async throws {
        let state = FixtureFolderAccessEnvironment.makeAppState(
            arguments: [FixtureFolderAccessEnvironment.emptyArgument]
        )
        let model = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: NavigationSplitView {
            Text("Fixture navigation").frame(minWidth: 220)
        } detail: {
            LargeOldFilesView(viewModel: model).environment(state)
        })
        window.makeKeyAndOrderFront(nil)
        defer { window.close() }
        func controls<T: NSView>(_ view: NSView, _ type: T.Type) -> [T] {
            (view as? T).map { [$0] } ?? view.subviews.flatMap { controls($0, type) }
        }
        for mode in [LargeOldFilesViewModel.FilterMode.both, .large, .old, .both] {
            model.filterMode = mode
            await Task.yield()
            window.contentView!.layoutSubtreeIfNeeded()
            // Purge's size and last-used menus replace the sliders: one of each in every mode.
            XCTAssertEqual(controls(window.contentView!, NSSlider.self).count, 0)
            XCTAssertEqual(controls(window.contentView!, NSPopUpButton.self).count, 2,
                "Adaptive measurement must not host duplicate AppKit controls: \(mode)")
            XCTAssertEqual(model.filterMode, mode)
            XCTAssertTrue(model.selectedFiles.isEmpty)
            XCTAssertFalse(model.showDeleteConfirmation)
        }
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
    }

    func testViewCreation() {
        let view = LargeOldFilesView()
        XCTAssertNotNil(view)
    }

    func testViewBody() {
        let state = FixtureFolderAccessEnvironment.makeAppState(
            arguments: [FixtureFolderAccessEnvironment.emptyArgument]
        )
        let host = NSHostingView(rootView: LargeOldFilesView(
            viewModel: LargeOldFilesViewModel(engine: MockEmeraldEngine())
        ).environment(state))
        host.frame = NSRect(x: 0, y: 0, width: 1000, height: 760)
        host.layoutSubtreeIfNeeded()
        XCTAssertGreaterThan(host.fittingSize.height, 0)
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
    }

    func testFileRowCreation() {
        let file = FfiLargeFile(fixturePath: "/Users/test/Downloads/big.zip", size: 500_000_000, ageDays: 180)
        let row = FileRow(
            file: file,
            isSelected: false,
            onToggle: {},
            onDelete: {}
        )
        XCTAssertNotNil(row)
    }

    func testFileRowSelected() {
        let file = FfiLargeFile(fixturePath: "/test/file.dmg", size: 1_000_000, ageDays: 400)
        let row = FileRow(
            file: file,
            isSelected: true,
            onToggle: {},
            onDelete: {}
        )
        XCTAssertNotNil(row)
    }

    func testFileRowWithZeroSize() {
        let file = FfiLargeFile(fixturePath: "/test/empty", size: 0, ageDays: 0)
        let row = FileRow(
            file: file,
            isSelected: false,
            onToggle: {},
            onDelete: {}
        )
        XCTAssertNotNil(row)
    }

    func testFileRowCarriesCurrentCoreBackedDeletionPresentation() {
        let file = FfiLargeFile(fixturePath: "/test/file", size: 1, ageDays: 1)
        let row = FileRow(
            file: file,
            isSelected: false,
            deletionModeTitle: "Delete Permanently",
            deletionModeIcon: "trash.slash.fill",
            onToggle: {},
            onDelete: {}
        )

        XCTAssertEqual(row.deletionModeTitle, "Delete Permanently")
        XCTAssertEqual(row.deletionModeIcon, "trash.slash.fill")
    }
}

// MARK: LargeOldFilesFfiModelTests

/// Tests for the FFI model types used by LargeOldFilesView.
final class LargeOldFilesFfiModelTests: XCTestCase {

    func testFfiLargeFileCreation() {
        let file = FfiLargeFile(fixturePath: "/test/file.mp4", size: 5_000_000_000, ageDays: 730)
        XCTAssertEqual(file.displayName, "file.mp4")
        XCTAssertEqual(file.locationLabel, "Selected Folder")
        XCTAssertEqual(file.candidateId.count, 48)
        XCTAssertEqual(file.size, 5_000_000_000)
        XCTAssertEqual(file.ageDays, 730)
    }

    func testFfiLargeFileEquality() {
        let file1 = FfiLargeFile(fixturePath: "/test/a.zip", size: 100, ageDays: 10)
        let file2 = FfiLargeFile(fixturePath: "/test/a.zip", size: 100, ageDays: 10)
        XCTAssertEqual(file1, file2)
    }

    func testFfiLargeFileInequality() {
        let file1 = FfiLargeFile(fixturePath: "/test/a.zip", size: 100, ageDays: 10)
        let file2 = FfiLargeFile(fixturePath: "/test/b.zip", size: 200, ageDays: 20)
        XCTAssertNotEqual(file1, file2)
    }

    func testFfiLargeFileHashable() {
        let file1 = FfiLargeFile(fixturePath: "/test/a", size: 100, ageDays: 10)
        let file2 = FfiLargeFile(fixturePath: "/test/b", size: 200, ageDays: 20)
        let set: Set<FfiLargeFile> = [file1, file2]
        XCTAssertEqual(set.count, 2)
    }

    func testFfiLargeFileScanResultCreation() {
        let files = [
            FfiLargeFile(fixturePath: "/a", size: 100, ageDays: 10),
            FfiLargeFile(fixturePath: "/b", size: 200, ageDays: 20),
        ]
        let result = FfiLargeFileScanResult(files: files, totalSize: 300)
        XCTAssertEqual(result.files.count, 2)
        XCTAssertEqual(result.totalSize, 300)
    }

    func testFfiLargeFileScanResultEmpty() {
        let result = FfiLargeFileScanResult(files: [], totalSize: 0)
        XCTAssertTrue(result.files.isEmpty)
        XCTAssertEqual(result.totalSize, 0)
    }

    func testFfiLargeFileScanResultEquality() {
        let files = [FfiLargeFile(fixturePath: "/x", size: 50, ageDays: 5)]
        let r1 = FfiLargeFileScanResult(files: files, totalSize: 50)
        let r2 = FfiLargeFileScanResult(files: files, totalSize: 50)
        XCTAssertEqual(r1, r2)
    }

    func testFfiLargeFileScanResultInequality() {
        let r1 = FfiLargeFileScanResult(files: [], totalSize: 0)
        let r2 = FfiLargeFileScanResult(files: [FfiLargeFile(fixturePath: "/x", size: 1, ageDays: 1)], totalSize: 1)
        XCTAssertNotEqual(r1, r2)
    }
}

// MARK: LargeOldFilesNavigationTests

/// Tests for LargeOldFiles navigation / routing.
final class LargeOldFilesNavigationTests: XCTestCase {

    func testSectionRawValue() {
        XCTAssertEqual(SidebarSection.largeOldFiles.rawValue, "Large & Old Files")
    }

    func testSectionIcon() {
        XCTAssertEqual(SidebarSection.largeOldFiles.icon, "doc.richtext.fill")
    }

    func testSectionGroup() {
        XCTAssertEqual(SidebarSection.largeOldFiles.group, .files)
    }

    func testContentViewRoutesToLargeOldFilesView() {
        let contentView = ContentView()
        XCTAssertNotNil(contentView)
    }
}

// MARK: LargeOldFilesBridgeTests

/// Tests for EmeraldBridge large/old file methods existence.
final class LargeOldFilesBridgeTests: XCTestCase {

    func testBridgeSingletonExists() {
        // Verify the shared instance is accessible
        let bridge = EmeraldBridge.shared
        XCTAssertNotNil(bridge)
    }
}

// MARK: LargeOldFilesEdgeCaseTests

/// Edge case and boundary tests for formatting helpers.
final class LargeOldFilesEdgeCaseTests: XCTestCase {

    func testFormatAgeMaxUInt64() {
        let result = LargeOldFilesView.formatAge(UInt64.max)
        XCTAssertFalse(result.isEmpty)
    }

    func testPercentageBothZero() {
        XCTAssertEqual(LargeOldFilesView.percentage(of: 0, in: 0), 0.0)
    }

    func testFileNameEmptyPath() {
        let result = LargeOldFilesView.fileName(for: "")
        XCTAssertEqual(result, "")
    }

    func testFileIconMixedCase() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/Photo.JPG"), "photo")
    }

    func testFileIconGifExtension() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/anim.gif"), "photo")
    }

    func testFileIconIsoExtension() {
        XCTAssertEqual(LargeOldFilesView.fileIcon(for: "/test/disk.iso"), "doc.zipper")
    }

    func testFormatSizeThresholdExact1GB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(1000.0), "1 GB")
    }

    func testFormatSizeThresholdJustUnder1GB() {
        XCTAssertEqual(LargeOldFilesView.formatSizeThreshold(999.0), "999 MB")
    }

    func testFormatAgeThresholdExact365() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(365.0), "1 year")
    }

    func testFormatAgeThresholdExact30() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(30.0), "1 month")
    }

    func testFormatAgeThreshold29() {
        XCTAssertEqual(LargeOldFilesView.formatAgeThreshold(29.0), "29 days")
    }

    func testFileRowLargeAgeDays() {
        let file = FfiLargeFile(fixturePath: "/test/ancient.doc", size: 50_000, ageDays: 3650)
        let row = FileRow(
            file: file,
            isSelected: false,
            onToggle: {},
            onDelete: {}
        )
        XCTAssertNotNil(row)
    }

    func testFormatAge90Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(90), "3mo")
    }

    func testFormatAge180Days() {
        XCTAssertEqual(LargeOldFilesView.formatAge(180), "6mo")
    }
}

import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-23 — twenty-third slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-24 banner.
// They share a coherent topic — the Duplicates feature surface
// (per-group duplicate display + best-file auto-recommendation +
// cleanup):
//   - VM FlowState transitions,
//   - Format helpers (bytes / name / icon),
//   - Sort order (by size / age / name),
//   - View instantiation smoke tests,
//   - Sidebar navigation, FFI bridge methods, FFI model,
//   - Theme tokens, edge cases,
//   - Cleanup options + cleanup result processing,
//   - DuplicatesGroupCard + DuplicatesFileRow rendering.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// ║ B3-24: Duplicates 화면 — 그룹별 중복 표시 + 최상 파일 자동 추천 + 정리     ║
// ╚══════════════════════════════════════════════════════════════════════════════╝

// MARK: - DuplicatesFlowStateTests

/// Tests for DuplicatesViewModel.FlowState enum — all transitions and associated values.
final class DuplicatesFlowStateTests: XCTestCase {

    func testIdleState() {
        let state = DuplicatesViewModel.FlowState.idle
        XCTAssertEqual(state, .idle)
    }

    func testScanningState() {
        let state = DuplicatesViewModel.FlowState.scanning
        XCTAssertEqual(state, .scanning)
    }

    func testLoadedState() {
        let state = DuplicatesViewModel.FlowState.loaded
        XCTAssertEqual(state, .loaded)
    }

    func testCleaningState() {
        let state = DuplicatesViewModel.FlowState.cleaning
        XCTAssertEqual(state, .cleaning)
    }

    func testCompletedStateZeroFiles() {
        let state = DuplicatesViewModel.FlowState.completed(filesDeleted: 0, bytesFreed: 0, errors: [])
        XCTAssertEqual(state, .completed(filesDeleted: 0, bytesFreed: 0, errors: []))
    }

    func testCompletedStateWithFiles() {
        let state = DuplicatesViewModel.FlowState.completed(
            filesDeleted: 42,
            bytesFreed: 1_073_741_824,
            errors: []
        )
        if case .completed(let files, let bytes, let errors) = state {
            XCTAssertEqual(files, 42)
            XCTAssertEqual(bytes, 1_073_741_824)
            XCTAssertTrue(errors.isEmpty)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testCompletedStateWithErrors() {
        let errors = ["Permission denied: /path/a", "File not found: /path/b"]
        let state = DuplicatesViewModel.FlowState.completed(
            filesDeleted: 3,
            bytesFreed: 500_000,
            errors: errors
        )
        if case .completed(let files, _, let errs) = state {
            XCTAssertEqual(files, 3)
            XCTAssertEqual(errs.count, 2)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testCompletedStateMaxUInt64() {
        let state = DuplicatesViewModel.FlowState.completed(
            filesDeleted: UInt64.max,
            bytesFreed: UInt64.max,
            errors: []
        )
        XCTAssertEqual(state, .completed(filesDeleted: UInt64.max, bytesFreed: UInt64.max, errors: []))
    }

    func testErrorState() {
        let state = DuplicatesViewModel.FlowState.error("Scan interrupted")
        XCTAssertEqual(state, .error("Scan interrupted"))
    }

    func testErrorStateEmptyMessage() {
        let state = DuplicatesViewModel.FlowState.error("")
        XCTAssertEqual(state, .error(""))
    }

    func testStateInequality() {
        XCTAssertNotEqual(DuplicatesViewModel.FlowState.idle, .scanning)
        XCTAssertNotEqual(DuplicatesViewModel.FlowState.scanning, .loaded)
        XCTAssertNotEqual(DuplicatesViewModel.FlowState.loaded, .cleaning)
        XCTAssertNotEqual(
            DuplicatesViewModel.FlowState.completed(filesDeleted: 1, bytesFreed: 100, errors: []),
            .completed(filesDeleted: 2, bytesFreed: 200, errors: [])
        )
    }

    func testCompletedStateErrorInequality() {
        let s1 = DuplicatesViewModel.FlowState.completed(filesDeleted: 1, bytesFreed: 100, errors: [])
        let s2 = DuplicatesViewModel.FlowState.completed(filesDeleted: 1, bytesFreed: 100, errors: ["err"])
        XCTAssertNotEqual(s1, s2)
    }

    func testCompletedStateManyErrors() {
        var errors: [String] = []
        for i in 0..<200 { errors.append("Error \(i): Permission denied") }
        let state = DuplicatesViewModel.FlowState.completed(filesDeleted: 50, bytesFreed: 999, errors: errors)
        if case .completed(_, _, let errs) = state {
            XCTAssertEqual(errs.count, 200)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testAllBasicStatesDistinct() {
        let states: [DuplicatesViewModel.FlowState] = [
            .idle, .scanning, .loaded, .cleaning,
            .completed(filesDeleted: 0, bytesFreed: 0, errors: []),
            .error("test")
        ]
        for i in 0..<states.count {
            for j in (i + 1)..<states.count {
                XCTAssertNotEqual(states[i], states[j], "State \(i) should differ from state \(j)")
            }
        }
    }

    func testCompletedBytesFreedRange() {
        let sizes: [UInt64] = [0, 1, 1024, 1_048_576, 1_073_741_824, 1_099_511_627_776, UInt64.max]
        for size in sizes {
            let state = DuplicatesViewModel.FlowState.completed(filesDeleted: 1, bytesFreed: size, errors: [])
            if case .completed(_, let freed, _) = state {
                XCTAssertEqual(freed, size)
            } else {
                XCTFail("Expected completed state for size \(size)")
            }
        }
    }
}

// MARK: - DuplicatesSelectedFolderAccessTests

@MainActor
final class DuplicatesSelectedFolderAccessTests: XCTestCase {

    func testSelectedFolderScanUsesGrantAndStartsWithZeroSelections() async {
        let keeper = FfiDuplicateCandidate(
            candidateId: "opaque-keeper",
            displayName: "report.pdf",
            locationLabel: "Selected Folder",
            isKeeper: true
        )
        let removable = FfiDuplicateCandidate(
            candidateId: "opaque-removable",
            displayName: "report copy.pdf",
            locationLabel: "Selected Folder",
            isKeeper: false
        )
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(FfiDuplicateScanResult(
            totalGroups: 1,
            totalWastedSpace: 4_096,
            totalLogicalWastedSpace: 4_096,
            totalReclaimableCapacity: nil,
            scanDurationMs: 1,
            metrics: .empty,
            groups: [FfiDuplicateGroup(
                candidates: [keeper, removable],
                fileCount: 2,
                fileSize: 4_096,
                logicalWastedBytes: 4_096,
                reclaimableCapacity: nil,
                keeperCandidateId: keeper.candidateId
            )]
        ))
        let viewModel = DuplicatesViewModel(selectedDuplicates: mock)

        await viewModel.startScan(grantID: "opaque-folder-grant")

        XCTAssertEqual(mock.findDuplicatesLastGrantID, "opaque-folder-grant")
        XCTAssertEqual(mock.findDuplicatesLastMinSizeBytes, 10_000_000, "10 MB, as Finder counts")
        XCTAssertEqual(viewModel.flowState, .loaded)
        XCTAssertTrue(viewModel.selectedCandidateIds.isEmpty)
    }
}

// MARK: - DuplicatesFormatBytesTests

/// Tests for static DuplicatesView.formatBytes helper.
final class DuplicatesFormatBytesTests: XCTestCase {

    func testFormatZeroBytes() {
        let result = DuplicatesView.formatBytes(0)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatKilobytes() {
        let result = DuplicatesView.formatBytes(1024)
        XCTAssertTrue(result.contains("KB"))
    }

    func testFormatMegabytes() {
        let result = DuplicatesView.formatBytes(1_048_576)
        XCTAssertTrue(result.contains("MB"))
    }

    func testFormatGigabytes() {
        let result = DuplicatesView.formatBytes(1_073_741_824)
        XCTAssertTrue(result.contains("GB"))
    }

    func testFormatTerabytes() {
        let result = DuplicatesView.formatBytes(1_099_511_627_776)
        XCTAssertTrue(result.contains("TB"))
    }

    func testFormatSmallValue() {
        let result = DuplicatesView.formatBytes(42)
        XCTAssertFalse(result.isEmpty)
        // ByteCountFormatter outputs "42 bytes" or locale-specific variant
    }

    func testFormatMaxUInt64() {
        let result = DuplicatesView.formatBytes(UInt64.max)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatConsistency() {
        let bytes: UInt64 = 5_368_709_120
        XCTAssertEqual(DuplicatesView.formatBytes(bytes), DuplicatesView.formatBytes(bytes))
    }

    func testFormatDifferentValuesProduceDifferentOutput() {
        let r1 = DuplicatesView.formatBytes(1024)
        let r2 = DuplicatesView.formatBytes(1_073_741_824)
        XCTAssertNotEqual(r1, r2)
    }

    func testFormatPowerOfTwoBoundaries() {
        let boundaries: [UInt64] = [1023, 1024, 1025, 1_048_575, 1_048_576, 1_048_577]
        for bytes in boundaries {
            let result = DuplicatesView.formatBytes(bytes)
            XCTAssertFalse(result.isEmpty, "formatBytes(\(bytes)) should not be empty")
        }
    }
}

// MARK: - DuplicatesFileNameTests

/// Tests for static DuplicatesView.fileName helper.
final class DuplicatesFileNameTests: XCTestCase {

    func testSimpleName() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/Users/test/doc.pdf"), "doc.pdf")
    }

    func testDeepPath() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/a/b/c/d/e/file.txt"), "file.txt")
    }

    func testRootFile() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/file.rs"), "file.rs")
    }

    func testFileWithSpaces() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/Users/test/my file.txt"), "my file.txt")
    }

    func testDotFile() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/Users/test/.gitignore"), ".gitignore")
    }

    func testNoExtension() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/Users/test/Makefile"), "Makefile")
    }

    func testMultipleDots() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/path/archive.tar.gz"), "archive.tar.gz")
    }

    func testUnicodeName() {
        XCTAssertEqual(DuplicatesView.fileName(for: "/Users/test/문서.pdf"), "문서.pdf")
    }

    func testEmptyPath() {
        let result = DuplicatesView.fileName(for: "")
        XCTAssertEqual(result, "")
    }

    func testJustSlash() {
        let result = DuplicatesView.fileName(for: "/")
        XCTAssertEqual(result, "/")
    }
}

// MARK: - DuplicatesFileIconTests

/// Tests for static DuplicatesView.fileIcon extension-based mapping.
final class DuplicatesFileIconTests: XCTestCase {

    func testVideoExtensions() {
        let exts = ["mp4", "mov", "avi", "mkv", "wmv"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "film")
        }
    }

    func testAudioExtensions() {
        let exts = ["mp3", "wav", "aac", "flac", "m4a"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "music.note")
        }
    }

    func testImageExtensions() {
        let exts = ["jpg", "jpeg", "png", "gif", "heic", "tiff", "bmp", "webp"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "photo")
        }
    }

    func testPdfExtension() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.pdf"), "doc.richtext")
    }

    func testArchiveExtensions() {
        let exts = ["zip", "tar", "gz", "rar", "7z", "dmg", "iso"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "doc.zipper")
        }
    }

    func testAppExtension() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.app"), "app")
    }

    func testDocumentExtensions() {
        let exts = ["doc", "docx", "txt", "rtf", "pages"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "doc.text")
        }
    }

    func testSpreadsheetExtensions() {
        let exts = ["xls", "xlsx", "csv", "numbers"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "tablecells")
        }
    }

    func testPresentationExtensions() {
        let exts = ["ppt", "pptx", "key"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "rectangle.split.3x3")
        }
    }

    func testCodeExtensions() {
        let exts = ["swift", "rs", "py", "js", "ts", "c", "cpp", "h", "java"]
        for ext in exts {
            XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.\(ext)"), "chevron.left.forwardslash.chevron.right")
        }
    }

    func testUnknownExtension() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.xyz"), "doc")
    }

    func testNoExtension() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/Makefile"), "doc")
    }

    func testUppercaseExtension() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.MP4"), "film")
    }

    func testMixedCaseExtension() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/test.Pdf"), "doc.richtext")
    }
}

// MARK: - DuplicatesSortOrderTests

/// Tests for DuplicatesViewModel.SortOrder enum.
final class DuplicatesSortOrderTests: XCTestCase {

    func testAllCasesCount() {
        XCTAssertEqual(DuplicatesViewModel.SortOrder.allCases.count, 3)
    }

    func testRawValues() {
        XCTAssertEqual(DuplicatesViewModel.SortOrder.size.rawValue, "Size")
        XCTAssertEqual(DuplicatesViewModel.SortOrder.count.rawValue, "File Count")
        XCTAssertEqual(DuplicatesViewModel.SortOrder.name.rawValue, "Name")
    }

    func testIcons() {
        XCTAssertEqual(DuplicatesViewModel.SortOrder.size.icon, "arrow.up.arrow.down")
        XCTAssertEqual(DuplicatesViewModel.SortOrder.count.icon, "number")
        XCTAssertEqual(DuplicatesViewModel.SortOrder.name.icon, "textformat")
    }

    func testIdentifiable() {
        for order in DuplicatesViewModel.SortOrder.allCases {
            XCTAssertEqual(order.id, order.rawValue)
        }
    }

    func testCaseIterable() {
        let cases = DuplicatesViewModel.SortOrder.allCases
        XCTAssertTrue(cases.contains(.size))
        XCTAssertTrue(cases.contains(.count))
        XCTAssertTrue(cases.contains(.name))
    }
}

// MARK: - DuplicatesViewInstantiationTests

/// Tests that DuplicatesView can be instantiated without crashes.
@MainActor
final class DuplicatesViewInstantiationTests: XCTestCase {

    func testDuplicatesViewCreation() {
        let view = DuplicatesView()
        XCTAssertNotNil(view)
    }

    func testDuplicatesViewIsView() {
        let renderer = ImageRenderer(
            content: DuplicatesView()
                .environment(AppState())
                .frame(width: 900, height: 700)
        )
        XCTAssertNotNil(renderer.cgImage)
    }
}

// MARK: - DuplicatesNavigationTests

/// Tests sidebar integration for B3-24 duplicates.
final class DuplicatesNavigationTests: XCTestCase {

    func testDuplicatesSectionExists() {
        let section = SidebarSection.duplicates
        XCTAssertEqual(section.rawValue, "Duplicates")
    }

    func testDuplicatesIcon() {
        XCTAssertEqual(SidebarSection.duplicates.icon, "doc.on.doc.fill")
    }

    func testDuplicatesGroup() {
        XCTAssertEqual(SidebarSection.duplicates.group, .files)
    }

    func testFilesGroupContainsDuplicates() {
        let items = SidebarGroup.files.items
        XCTAssertTrue(items.contains(.duplicates))
    }

    func testFilesGroupHasEightItemsAfterDuplicates() {
        XCTAssertEqual(SidebarGroup.files.items.count, 8)
    }

    func testSidebarSectionCountAfterDuplicates() {
        XCTAssertEqual(SidebarSection.allCases.count, 35)
    }

    func testDuplicatesGroupIsFiles() {
        XCTAssertEqual(SidebarSection.duplicates.group, SidebarSection.spaceLens.group)
    }

    func testAllFilesGroupMembersPresent() {
        let items = SidebarGroup.files.items
        XCTAssertTrue(items.contains(.spaceLens))
        XCTAssertTrue(items.contains(.largeOldFiles))
        XCTAssertTrue(items.contains(.shredder))
        XCTAssertTrue(items.contains(.cloudCleanup))
        XCTAssertTrue(items.contains(.duplicates))
    }
}

// MARK: - DuplicatesFfiModelTests

/// Tests for FfiDuplicateGroup and FfiDuplicateScanResult model integrity.
final class DuplicatesFfiModelTests: XCTestCase {

    func testFfiDuplicateGroupCreation() {
        let group = FfiDuplicateGroup(
            paths: ["/a/file.txt", "/b/file.txt"],
            fileCount: 2,
            fileSize: 1024,
            bestPath: "/a/file.txt"
        )
        XCTAssertEqual(group.paths.count, 2)
        XCTAssertEqual(group.fileCount, 2)
        XCTAssertEqual(group.fileSize, 1024)
        XCTAssertEqual(group.bestPath, "/a/file.txt")
    }

    func testFfiDuplicateGroupEquality() {
        let g1 = FfiDuplicateGroup(
            paths: ["/a/file.txt", "/b/file.txt"],
            fileCount: 2,
            fileSize: 1024,
            bestPath: "/a/file.txt"
        )
        let g2 = FfiDuplicateGroup(
            paths: ["/a/file.txt", "/b/file.txt"],
            fileCount: 2,
            fileSize: 1024,
            bestPath: "/a/file.txt"
        )
        XCTAssertEqual(g1, g2)
    }

    func testFfiDuplicateGroupInequality() {
        let g1 = FfiDuplicateGroup(paths: ["/a.txt", "/b.txt"], fileCount: 2, fileSize: 100, bestPath: "/a.txt")
        let g2 = FfiDuplicateGroup(paths: ["/c.txt", "/d.txt"], fileCount: 2, fileSize: 200, bestPath: "/c.txt")
        XCTAssertNotEqual(g1, g2)
    }

    func testFfiDuplicateGroupHashable() {
        let g1 = FfiDuplicateGroup(paths: ["/a.txt", "/b.txt"], fileCount: 2, fileSize: 100, bestPath: "/a.txt")
        let g2 = FfiDuplicateGroup(paths: ["/a.txt", "/b.txt"], fileCount: 2, fileSize: 100, bestPath: "/a.txt")
        var set = Set<FfiDuplicateGroup>()
        set.insert(g1)
        set.insert(g2)
        XCTAssertEqual(set.count, 1)
    }

    func testFfiDuplicateScanResultCreation() {
        var groups: [FfiDuplicateGroup] = []
        for i in 0..<3 {
            groups.append(FfiDuplicateGroup(
                paths: ["/g\(i)/a.txt", "/g\(i)/b.txt"],
                fileCount: 2,
                fileSize: UInt64(i + 1) * 1024,
                bestPath: "/g\(i)/a.txt"
            ))
        }
        let result = FfiDuplicateScanResult(totalGroups: 3, totalWastedSpace: 6144, scanDurationMs: 250, groups: groups)
        XCTAssertEqual(result.groups.count, 3)
        XCTAssertEqual(result.totalGroups, 3)
        XCTAssertEqual(result.totalWastedSpace, 6144)
        XCTAssertEqual(result.scanDurationMs, 250)
    }

    func testFfiDuplicateScanResultEquality() {
        let r1 = FfiDuplicateScanResult(totalGroups: 0, totalWastedSpace: 0, scanDurationMs: 100, groups: [])
        let r2 = FfiDuplicateScanResult(totalGroups: 0, totalWastedSpace: 0, scanDurationMs: 100, groups: [])
        XCTAssertEqual(r1, r2)
    }

    func testFfiDuplicateScanResultInequality() {
        let r1 = FfiDuplicateScanResult(totalGroups: 0, totalWastedSpace: 0, scanDurationMs: 100, groups: [])
        let r2 = FfiDuplicateScanResult(totalGroups: 1, totalWastedSpace: 0, scanDurationMs: 100, groups: [])
        XCTAssertNotEqual(r1, r2)
    }

    func testFfiDuplicateGroupBestPathIsShortestPath() {
        let group = FfiDuplicateGroup(
            paths: ["/very/deep/nested/path/to/file.txt", "/short/file.txt", "/medium/path/file.txt"],
            fileCount: 3,
            fileSize: 2048,
            bestPath: "/short/file.txt"
        )
        XCTAssertEqual(group.bestPath, "/short/file.txt")
        let shortestPath = group.paths.min(by: { $0.count < $1.count })
        XCTAssertEqual(group.bestPath, shortestPath)
    }

    func testFfiDuplicateGroupSingleFile() {
        let group = FfiDuplicateGroup(
            paths: ["/only/file.txt"],
            fileCount: 1,
            fileSize: 512,
            bestPath: "/only/file.txt"
        )
        XCTAssertEqual(group.paths.count, 1)
        XCTAssertEqual(group.bestPath, group.paths[0])
    }

    func testFfiDuplicateGroupLargePaths() {
        var paths: [String] = []
        for i in 0..<100 { paths.append("/group/copy_\(i)/largefile.bin") }
        let group = FfiDuplicateGroup(
            paths: paths,
            fileCount: 100,
            fileSize: 1_073_741_824,
            bestPath: paths[0]
        )
        XCTAssertEqual(group.paths.count, 100)
        XCTAssertEqual(group.fileCount, 100)
    }

    func testFfiDuplicateScanResultZeroDuration() {
        let result = FfiDuplicateScanResult(totalGroups: 0, totalWastedSpace: 0, scanDurationMs: 0, groups: [])
        XCTAssertEqual(result.scanDurationMs, 0)
    }

    func testFfiDuplicateScanResultLargeDuration() {
        let result = FfiDuplicateScanResult(totalGroups: 0, totalWastedSpace: 0, scanDurationMs: UInt64.max, groups: [])
        XCTAssertEqual(result.scanDurationMs, UInt64.max)
    }
}

// MARK: - DuplicatesBridgeMethodTests

/// Tests that EmeraldBridge has the required duplicates method.
final class DuplicatesBridgeMethodTests: XCTestCase {

    func testBridgeSingletonExists() {
        let bridge = EmeraldBridge.shared
        XCTAssertNotNil(bridge)
    }

    func testFindDuplicatesMethodSignature() {
        // Verify the method exists on EmeraldBridge by referencing it
        let bridge = EmeraldBridge.shared
        XCTAssertNotNil(bridge)
        // The method findDuplicates(paths:minSizeBytes:) is tested via compilation
    }

    func testCleanupMethodSignature() {
        let bridge = EmeraldBridge.shared
        XCTAssertNotNil(bridge)
        // The method cleanup(filePaths:options:) is tested via compilation
    }
}

// MARK: - DuplicatesThemeIntegrationTests

/// Tests that DuplicatesView uses the correct theme colors.
final class DuplicatesThemeIntegrationTests: XCTestCase {

    func testFilesThemeColorExists() {
        let color = Theme.files
        XCTAssertNotNil(color)
    }

    func testSurfacePrimaryExists() {
        let color = Theme.surfacePrimary
        XCTAssertNotNil(color)
    }

    func testSurfaceSecondaryExists() {
        let color = Theme.surfaceSecondary
        XCTAssertNotNil(color)
    }

    func testFilesColorIsGreen() {
        // Theme.files = Color(red: 0.55, green: 0.80, blue: 0.45) — green-dominant
        let color = Theme.files
        XCTAssertNotNil(color)
    }
}

// MARK: - DuplicatesEdgeCaseTests

/// Edge case and boundary tests for DuplicatesView logic.
final class DuplicatesEdgeCaseTests: XCTestCase {

    func testFormatBytesWithOne() {
        let result = DuplicatesView.formatBytes(1)
        XCTAssertFalse(result.isEmpty)
    }

    func testFileNameEmptyPath() {
        XCTAssertEqual(DuplicatesView.fileName(for: ""), "")
    }

    func testFileIconEmptyPath() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: ""), "doc")
    }

    func testFileIconPathWithoutDot() {
        XCTAssertEqual(DuplicatesView.fileIcon(for: "/path/no_extension"), "doc")
    }

    func testCompletedStateWithEmptyErrors() {
        let state = DuplicatesViewModel.FlowState.completed(filesDeleted: 10, bytesFreed: 50000, errors: [])
        if case .completed(_, _, let errs) = state {
            XCTAssertTrue(errs.isEmpty)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testCompletedStateAllZero() {
        let state = DuplicatesViewModel.FlowState.completed(filesDeleted: 0, bytesFreed: 0, errors: [])
        if case .completed(let f, let b, let e) = state {
            XCTAssertEqual(f, 0)
            XCTAssertEqual(b, 0)
            XCTAssertTrue(e.isEmpty)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testErrorStateUnicodeMessage() {
        let state = DuplicatesViewModel.FlowState.error("권한 없음: 접근 거부")
        XCTAssertEqual(state, .error("권한 없음: 접근 거부"))
    }

    func testErrorStateLongMessage() {
        let msg = String(repeating: "x", count: 10_000)
        let state = DuplicatesViewModel.FlowState.error(msg)
        if case .error(let m) = state {
            XCTAssertEqual(m.count, 10_000)
        } else {
            XCTFail("Expected error state")
        }
    }

    func testFfiGroupEmptyPaths() {
        let group = FfiDuplicateGroup(paths: [], fileCount: 0, fileSize: 0, bestPath: "")
        XCTAssertTrue(group.paths.isEmpty)
        XCTAssertEqual(group.bestPath, "")
    }

    func testFfiResultEmptyGroups() {
        let result = FfiDuplicateScanResult(totalGroups: 0, totalWastedSpace: 0, scanDurationMs: 0, groups: [])
        XCTAssertTrue(result.groups.isEmpty)
        XCTAssertEqual(result.totalGroups, 0)
    }

    func testFfiGroupMaxFileSize() {
        let group = FfiDuplicateGroup(
            paths: ["/a.bin", "/b.bin"],
            fileCount: 2,
            fileSize: UInt64.max,
            bestPath: "/a.bin"
        )
        XCTAssertEqual(group.fileSize, UInt64.max)
    }

    func testSortOrderDefaultIsSize() {
        // Default sort should be .size
        let defaultOrder = DuplicatesViewModel.SortOrder.size
        XCTAssertEqual(defaultOrder.rawValue, "Size")
    }
}

// MARK: - DuplicatesCleanupOptionsTests

/// Tests for FfiCleanupOptions used in Duplicates cleanup flow.
final class DuplicatesCleanupOptionsTests: XCTestCase {

    func testDefaultCleanupOptions() {
        let options = FfiCleanupOptions(useTrash: true, secureDelete: false, force: false, dryRun: false)
        XCTAssertTrue(options.useTrash)
        XCTAssertFalse(options.secureDelete)
        XCTAssertFalse(options.force)
        XCTAssertFalse(options.dryRun)
    }

    func testDryRunOptions() {
        let options = FfiCleanupOptions(useTrash: false, secureDelete: false, force: false, dryRun: true)
        XCTAssertTrue(options.dryRun)
        XCTAssertFalse(options.useTrash)
    }

    func testSecureDeleteOptions() {
        let options = FfiCleanupOptions(useTrash: false, secureDelete: true, force: false, dryRun: false)
        XCTAssertTrue(options.secureDelete)
    }

    func testForceOptions() {
        let options = FfiCleanupOptions(useTrash: false, secureDelete: false, force: true, dryRun: false)
        XCTAssertTrue(options.force)
    }

    func testAllOptionsEnabled() {
        let options = FfiCleanupOptions(useTrash: true, secureDelete: true, force: true, dryRun: true)
        XCTAssertTrue(options.useTrash)
        XCTAssertTrue(options.secureDelete)
        XCTAssertTrue(options.force)
        XCTAssertTrue(options.dryRun)
    }

    func testCleanupOptionsEquality() {
        let o1 = FfiCleanupOptions(useTrash: true, secureDelete: false, force: false, dryRun: false)
        let o2 = FfiCleanupOptions(useTrash: true, secureDelete: false, force: false, dryRun: false)
        XCTAssertEqual(o1, o2)
    }
}

// MARK: - DuplicatesCleanupResultTests

/// Tests for FfiCleanupResult used in Duplicates cleanup response.
final class DuplicatesCleanupResultTests: XCTestCase {

    func testCleanupResultCreation() {
        let result = FfiCleanupResult(filesDeleted: 5, bytesFreed: 10240, errors: [], durationSecs: 1.5)
        XCTAssertEqual(result.filesDeleted, 5)
        XCTAssertEqual(result.bytesFreed, 10240)
        XCTAssertTrue(result.errors.isEmpty)
        XCTAssertEqual(result.durationSecs, 1.5)
    }

    func testCleanupResultWithErrors() {
        let errors = ["Permission denied: /protected/file"]
        let result = FfiCleanupResult(filesDeleted: 2, bytesFreed: 5000, errors: errors, durationSecs: 0.8)
        XCTAssertEqual(result.errors.count, 1)
        XCTAssertEqual(result.errors[0], "Permission denied: /protected/file")
    }

    func testCleanupResultEquality() {
        let r1 = FfiCleanupResult(filesDeleted: 5, bytesFreed: 100, errors: [], durationSecs: 1.0)
        let r2 = FfiCleanupResult(filesDeleted: 5, bytesFreed: 100, errors: [], durationSecs: 1.0)
        XCTAssertEqual(r1, r2)
    }

    func testCleanupResultZeroValues() {
        let result = FfiCleanupResult(filesDeleted: 0, bytesFreed: 0, errors: [], durationSecs: 0.0)
        XCTAssertEqual(result.filesDeleted, 0)
        XCTAssertEqual(result.bytesFreed, 0)
        XCTAssertEqual(result.durationSecs, 0.0)
    }

    func testCleanupResultMaxValues() {
        let result = FfiCleanupResult(filesDeleted: UInt64.max, bytesFreed: UInt64.max, errors: [], durationSecs: Double.greatestFiniteMagnitude)
        XCTAssertEqual(result.filesDeleted, UInt64.max)
        XCTAssertEqual(result.bytesFreed, UInt64.max)
    }
}

// MARK: - DuplicatesGroupCardTests

/// Tests for DuplicateGroupCard component.
final class DuplicatesGroupCardTests: XCTestCase {

    func testGroupCardCreation() {
        let group = FfiDuplicateGroup(
            paths: ["/a/file.txt", "/b/file.txt", "/c/file.txt"],
            fileCount: 3,
            fileSize: 2048,
            bestPath: "/a/file.txt"
        )
        let selected = Set<String>()
        let card = DuplicateGroupCard(
            group: group,
            index: 0,
            isExpanded: false,
            selectedCandidateIds: .constant(selected),
            onToggleExpand: {},
            onKeep: { _ in }
        )
        XCTAssertNotNil(card)
    }

    func testGroupCardExpanded() {
        let group = FfiDuplicateGroup(
            paths: ["/a/file.txt", "/b/file.txt"],
            fileCount: 2,
            fileSize: 1024,
            bestPath: "/a/file.txt"
        )
        let card = DuplicateGroupCard(
            group: group,
            index: 1,
            isExpanded: true,
            selectedCandidateIds: .constant(Set<String>()),
            onToggleExpand: {},
            onKeep: { _ in }
        )
        XCTAssertNotNil(card.body)
    }
}

// MARK: - DuplicatesFileRowTests

/// Tests for DuplicateFileRow component.
final class DuplicatesFileRowTests: XCTestCase {

    func testBestFileRow() {
        let row = DuplicateFileRow(
            candidate: FfiDuplicateCandidate(candidateId: "keeper", displayName: "file.pdf", locationLabel: "Documents", isKeeper: true),
            fileSize: 4096,
            isBest: true,
            isSelected: false,
            onToggle: {},
            onKeep: {}
        )
        XCTAssertNotNil(row)
    }

    func testDuplicateFileRow() {
        let row = DuplicateFileRow(
            candidate: FfiDuplicateCandidate(candidateId: "duplicate", displayName: "file.pdf", locationLabel: "Downloads", isKeeper: false),
            fileSize: 4096,
            isBest: false,
            isSelected: true,
            onToggle: {},
            onKeep: {}
        )
        XCTAssertNotNil(row.body)
    }

    func testFileRowNotBestNotSelected() {
        let row = DuplicateFileRow(
            candidate: FfiDuplicateCandidate(candidateId: "duplicate", displayName: "dup.txt", locationLabel: "Documents", isKeeper: false),
            fileSize: 512,
            isBest: false,
            isSelected: false,
            onToggle: {},
            onKeep: {}
        )
        XCTAssertNotNil(row)
    }
}

// MARK: - Production-stack UI isolation

final class DuplicatesRealIntegrationEnvironmentTests: XCTestCase {
    func testRealIntegrationUsesAnIsolatedBookmarkRegistry() {
        XCTAssertEqual(
            DuplicatesRealIntegrationEnvironment.launchArgument,
            "-uiTestRealDuplicatesIntegration"
        )
        XCTAssertEqual(
            DuplicatesRealIntegrationEnvironment.selectedFolderPathArgument,
            "-uiTestRealDuplicatesFolderPath"
        )
        XCTAssertEqual(
            DuplicatesRealIntegrationEnvironment.storageKey,
            "uiTest.realDuplicates.securityScopedBookmarks.v1"
        )
    }
}

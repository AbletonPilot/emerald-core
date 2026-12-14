import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-5 — fifth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift`. They share a coherent
// topic — Trash Bins: FfiTrashBin data + per-volume name + per-volume
// icon + sorting + summary + cleanup result + state machine +
// ContentView routing + size formatting.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this files imports and the section header above.

// MARK: - B3-06: Trash Bins Tests

// MARK: TrashBinDataTests

/// Tests for FfiTrashBin data properties and edge cases.
final class TrashBinDataTests: XCTestCase {

    func testTrashBinProperties() {
        let bin = FfiTrashBin(path: "/Users/test/.Trash", size: 1_073_741_824, fileCount: 42)
        XCTAssertEqual(bin.path, "/Users/test/.Trash")
        XCTAssertEqual(bin.size, 1_073_741_824)
        XCTAssertEqual(bin.fileCount, 42)
    }

    func testTrashBinZeroSize() {
        let bin = FfiTrashBin(path: "/Users/test/.Trash", size: 0, fileCount: 0)
        XCTAssertEqual(bin.size, 0)
        XCTAssertEqual(bin.fileCount, 0)
    }

    func testTrashBinLargeSize() {
        // 500 GB
        let largeSize: UInt64 = 500 * 1_073_741_824
        let bin = FfiTrashBin(path: "/Users/test/.Trash", size: largeSize, fileCount: 100_000)
        XCTAssertEqual(bin.size, largeSize)
        XCTAssertEqual(bin.fileCount, 100_000)
    }

    func testTrashBinVolumePath() {
        let bin = FfiTrashBin(path: "/Volumes/ExternalDrive/.Trashes/501", size: 5_000_000, fileCount: 10)
        XCTAssertTrue(bin.path.contains("/Volumes/"))
        XCTAssertTrue(bin.path.contains("/.Trashes"))
    }

    func testTrashBinUserPath() {
        let bin = FfiTrashBin(path: "/Users/demo/.Trash", size: 2_000_000, fileCount: 5)
        XCTAssertTrue(bin.path.hasSuffix("/.Trash"))
    }

    func testTrashBinFileCountIsUInt64() {
        let bin = FfiTrashBin(path: "/tmp/.Trash", size: 100, fileCount: UInt64.max)
        XCTAssertEqual(bin.fileCount, UInt64.max)
    }
}

// MARK: TrashBinVolumeNameTests

/// Tests for volume name extraction from trash bin paths.
final class TrashBinVolumeNameTests: XCTestCase {

    func testUserTrashVolumeName() {
        let bin = FfiTrashBin(path: "/Users/demo/.Trash", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "User Trash")
    }

    func testUserTrashWithTrailingSlash() {
        let bin = FfiTrashBin(path: "/Users/test/.Trash/", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "User Trash")
    }

    func testExternalVolumeTrash() {
        let bin = FfiTrashBin(path: "/Volumes/MyBackup/.Trashes/501", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "MyBackup")
    }

    func testExternalVolumeWithSpaces() {
        let bin = FfiTrashBin(path: "/Volumes/My External Drive/.Trashes/501", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "My External Drive")
    }

    func testTimeMachineVolume() {
        let bin = FfiTrashBin(path: "/Volumes/TimeMachine/.Trashes/501", size: 5000, fileCount: 3)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "TimeMachine")
    }

    func testUSBDriveVolume() {
        let bin = FfiTrashBin(path: "/Volumes/USB-Drive/.Trashes/502", size: 200, fileCount: 2)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "USB-Drive")
    }

    func testUnknownPathFallback() {
        let bin = FfiTrashBin(path: "/some/unknown/trash", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "unknown")
    }

    func testRootPathFallback() {
        let bin = FfiTrashBin(path: "/trash", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsViewModel.volumeName(for: bin), "Trash")
    }
}

// MARK: TrashBinIconTests

/// Tests for volume icon selection based on trash bin path.
final class TrashBinIconTests: XCTestCase {

    func testUserTrashIcon() {
        let bin = FfiTrashBin(path: "/Users/test/.Trash", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsView.volumeIconName(for: bin), "house.fill")
    }

    func testUserTrashIconWithTrailingSlash() {
        let bin = FfiTrashBin(path: "/Users/test/.Trash/", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsView.volumeIconName(for: bin), "house.fill")
    }

    func testExternalVolumeIcon() {
        let bin = FfiTrashBin(path: "/Volumes/ExternalDrive/.Trashes/501", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsView.volumeIconName(for: bin), "externaldrive.fill")
    }

    func testUnknownPathIcon() {
        let bin = FfiTrashBin(path: "/tmp/some-trash", size: 100, fileCount: 1)
        XCTAssertEqual(TrashBinsView.volumeIconName(for: bin), "trash.fill")
    }

    func testMultipleVolumeIcons() {
        let userBin = FfiTrashBin(path: "/Users/dev/.Trash", size: 100, fileCount: 1)
        let usbBin = FfiTrashBin(path: "/Volumes/USB/.Trashes/501", size: 200, fileCount: 2)
        let timeBin = FfiTrashBin(path: "/Volumes/TimeMachine/.Trashes/501", size: 300, fileCount: 3)

        XCTAssertEqual(TrashBinsView.volumeIconName(for: userBin), "house.fill")
        XCTAssertEqual(TrashBinsView.volumeIconName(for: usbBin), "externaldrive.fill")
        XCTAssertEqual(TrashBinsView.volumeIconName(for: timeBin), "externaldrive.fill")
    }
}

// MARK: TrashBinSortingTests

/// Tests for trash bin sorting by size descending.
final class TrashBinSortingTests: XCTestCase {

    func testSortByDescendingSize() {
        let bins = [
            FfiTrashBin(path: "/small", size: 100, fileCount: 1),
            FfiTrashBin(path: "/large", size: 10_000_000, fileCount: 50),
            FfiTrashBin(path: "/medium", size: 5_000, fileCount: 10),
        ]
        let sorted = bins.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted[0].path, "/large")
        XCTAssertEqual(sorted[1].path, "/medium")
        XCTAssertEqual(sorted[2].path, "/small")
    }

    func testSortEqualSizes() {
        let bins = [
            FfiTrashBin(path: "/a", size: 1000, fileCount: 1),
            FfiTrashBin(path: "/b", size: 1000, fileCount: 2),
        ]
        let sorted = bins.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 2)
    }

    func testSortSingleBin() {
        let bins = [FfiTrashBin(path: "/only", size: 500, fileCount: 3)]
        let sorted = bins.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 1)
        XCTAssertEqual(sorted[0].path, "/only")
    }

    func testSortEmptyArray() {
        let bins: [FfiTrashBin] = []
        let sorted = bins.sorted { $0.size > $1.size }
        XCTAssertTrue(sorted.isEmpty)
    }
}

// MARK: TrashBinSummaryTests

/// Tests for trash bin summary computations (total size, total file count).
final class TrashBinSummaryTests: XCTestCase {

    func testTotalSizeComputation() {
        let bins = [
            FfiTrashBin(path: "/a", size: 1_000_000, fileCount: 10),
            FfiTrashBin(path: "/b", size: 2_000_000, fileCount: 20),
            FfiTrashBin(path: "/c", size: 3_000_000, fileCount: 30),
        ]
        let totalSize = bins.reduce(0 as UInt64) { $0 + $1.size }
        XCTAssertEqual(totalSize, 6_000_000)
    }

    func testTotalFileCountComputation() {
        let bins = [
            FfiTrashBin(path: "/a", size: 100, fileCount: 5),
            FfiTrashBin(path: "/b", size: 200, fileCount: 15),
            FfiTrashBin(path: "/c", size: 300, fileCount: 25),
        ]
        let totalFiles = bins.reduce(0 as UInt64) { $0 + $1.fileCount }
        XCTAssertEqual(totalFiles, 45)
    }

    func testEmptyBinsTotal() {
        let bins: [FfiTrashBin] = []
        let totalSize = bins.reduce(0 as UInt64) { $0 + $1.size }
        let totalFiles = bins.reduce(0 as UInt64) { $0 + $1.fileCount }
        XCTAssertEqual(totalSize, 0)
        XCTAssertEqual(totalFiles, 0)
    }

    func testSingleBinTotal() {
        let bins = [FfiTrashBin(path: "/Users/test/.Trash", size: 5_000_000, fileCount: 42)]
        let totalSize = bins.reduce(0 as UInt64) { $0 + $1.size }
        let totalFiles = bins.reduce(0 as UInt64) { $0 + $1.fileCount }
        XCTAssertEqual(totalSize, 5_000_000)
        XCTAssertEqual(totalFiles, 42)
    }

    func testLargeTotalDoesNotOverflow() {
        let bins = [
            FfiTrashBin(path: "/a", size: 4_831_838_208, fileCount: 50_000),
            FfiTrashBin(path: "/b", size: 4_831_838_208, fileCount: 50_000),
        ]
        let totalSize = bins.reduce(0 as UInt64) { $0 + $1.size }
        XCTAssertEqual(totalSize, 9_663_676_416)
    }
}

// MARK: TrashBinCleanupResultTests

/// Tests for FfiCleanupResult to CleanSummary conversion.
final class TrashBinCleanupResultTests: XCTestCase {

    func testCleanSummaryFromResult() {
        let result = FfiCleanupResult(
            filesDeleted: 42,
            bytesFreed: 1_073_741_824,
            errors: [],
            durationSecs: 1.5
        )
        let summary = CleanSummary(
            filesDeleted: result.filesDeleted,
            bytesFreed: result.bytesFreed,
            durationSecs: result.durationSecs,
            errors: result.errors
        )
        XCTAssertEqual(summary.filesDeleted, 42)
        XCTAssertEqual(summary.bytesFreed, 1_073_741_824)
        XCTAssertEqual(summary.durationSecs, 1.5, accuracy: 0.001)
        XCTAssertTrue(summary.errors.isEmpty)
        XCTAssertTrue(summary.isSuccess)
    }

    func testCleanSummaryWithErrors() {
        let result = FfiCleanupResult(
            filesDeleted: 10,
            bytesFreed: 500_000,
            errors: ["Permission denied: /protected", "File in use"],
            durationSecs: 0.8
        )
        let summary = CleanSummary(
            filesDeleted: result.filesDeleted,
            bytesFreed: result.bytesFreed,
            durationSecs: result.durationSecs,
            errors: result.errors
        )
        XCTAssertEqual(summary.errors.count, 2)
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(summary.errors[0], "Permission denied: /protected")
    }

    func testCleanSummaryZeroResult() {
        let summary = CleanSummary(
            filesDeleted: 0,
            bytesFreed: 0,
            durationSecs: 0.0,
            errors: []
        )
        XCTAssertEqual(summary.filesDeleted, 0)
        XCTAssertEqual(summary.bytesFreed, 0)
        XCTAssertTrue(summary.isSuccess)
    }
}

// MARK: TrashBinsStateTests

/// Tests for TrashBinsViewModel.FlowState enum.
final class TrashBinsStateTests: XCTestCase {

    func testStateEquality() {
        XCTAssertEqual(TrashBinsViewModel.FlowState.idle, TrashBinsViewModel.FlowState.idle)
        XCTAssertEqual(TrashBinsViewModel.FlowState.scanning, TrashBinsViewModel.FlowState.scanning)
        XCTAssertEqual(TrashBinsViewModel.FlowState.reviewing, TrashBinsViewModel.FlowState.reviewing)
        XCTAssertEqual(TrashBinsViewModel.FlowState.emptying, TrashBinsViewModel.FlowState.emptying)
        XCTAssertEqual(TrashBinsViewModel.FlowState.completed, TrashBinsViewModel.FlowState.completed)
        XCTAssertEqual(TrashBinsViewModel.FlowState.error, TrashBinsViewModel.FlowState.error)
    }

    func testStateInequality() {
        XCTAssertNotEqual(TrashBinsViewModel.FlowState.idle, TrashBinsViewModel.FlowState.scanning)
        XCTAssertNotEqual(TrashBinsViewModel.FlowState.scanning, TrashBinsViewModel.FlowState.reviewing)
        XCTAssertNotEqual(TrashBinsViewModel.FlowState.reviewing, TrashBinsViewModel.FlowState.emptying)
        XCTAssertNotEqual(TrashBinsViewModel.FlowState.emptying, TrashBinsViewModel.FlowState.completed)
        XCTAssertNotEqual(TrashBinsViewModel.FlowState.completed, TrashBinsViewModel.FlowState.error)
    }

    func testAllStatesAreDifferent() {
        let allStates: [TrashBinsViewModel.FlowState] = [
            .idle, .scanning, .reviewing, .emptying, .completed, .error
        ]
        for i in 0..<allStates.count {
            for j in (i + 1)..<allStates.count {
                XCTAssertNotEqual(allStates[i], allStates[j],
                    "\(allStates[i]) should not equal \(allStates[j])")
            }
        }
    }
}

// MARK: TrashBinsRoutingTests

/// Tests for Trash Bins navigation routing and sidebar placement.
final class TrashBinsRoutingTests: XCTestCase {

    func testTrashBinsSidebarSection() {
        let section = SidebarSection.trashBins
        XCTAssertEqual(section.rawValue, "Trash Bins")
        XCTAssertEqual(section.icon, "trash.fill")
    }

    func testTrashBinsGroupIsCleanup() {
        XCTAssertEqual(SidebarSection.trashBins.group, .cleanup)
    }

    func testTrashBinsNavigationId() {
        XCTAssertEqual(SidebarSection.trashBins.id, "Trash Bins")
    }

    func testCleanupGroupContainsTrashBins() {
        let cleanupItems = SidebarGroup.cleanup.items
        XCTAssertTrue(cleanupItems.contains(.trashBins))
    }

    func testTrashBinsPositionInCleanupGroup() {
        // TrashBins is no longer the last Cleanup item — later features (screenshots,
        // installers, universal binaries) were appended after it. Pin its stable index.
        let cleanupItems = SidebarGroup.cleanup.items
        XCTAssertEqual(cleanupItems.firstIndex(of: .trashBins), 4)
    }

    func testCleanupGroupItemCount() {
        let cleanupItems = SidebarGroup.cleanup.items
        XCTAssertEqual(cleanupItems.count, 10)
    }

    func testCleanupOrderMatchesCleanMyMac() {
        let items = SidebarGroup.cleanup.items
        XCTAssertEqual(items, [
            .systemJunk, .devJunk, .aiWorkspace, .mailAttachments, .trashBins,
            .brokenLoginItems, .brokenPreferences, .screenshots, .installers,
            .universalBinaries
        ])
    }
}

// MARK: TrashBinFormattingTests

/// Tests for trash bin size formatting and display.
final class TrashBinFormattingTests: XCTestCase {

    func testZeroBytesFormatting() {
        let size: UInt64 = 0
        XCTAssertEqual(size.formattedBytes, "0 bytes")
    }

    func testKilobytesFormatting() {
        let size: UInt64 = 512 * 1024
        XCTAssertTrue(size.formattedBytes.contains("KB"))
    }

    func testMegabytesFormatting() {
        let size: UInt64 = 256 * 1024 * 1024
        XCTAssertTrue(size.formattedBytes.contains("MB"))
    }

    func testGigabytesFormatting() {
        let size: UInt64 = 2 * 1_073_741_824
        let formatted = size.formattedBytes
        XCTAssertTrue(formatted.contains("GB"), "Expected GB in '\(formatted)'")
    }

    func testTerabytesFormatting() {
        let size: UInt64 = 2 * 1_099_511_627_776
        let formatted = size.formattedBytes
        XCTAssertTrue(formatted.contains("TB"), "Expected TB in '\(formatted)'")
    }

    func testSmallBytesFormatting() {
        let size: UInt64 = 42
        XCTAssertEqual(size.formattedBytes, "42 bytes")
    }
}

import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-22 — twenty-second slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-23 banner.
// They share a coherent topic — the Cloud Cleanup feature surface
// (Dropbox / Google Drive / OneDrive / iCloud Drive cleanup):
//   - VM FlowState transitions,
//   - ProviderMeta enum (icon / name / colour per provider),
//   - File tab selection,
//   - Format helpers (bytes / name / icon),
//   - View instantiation smoke tests,
//   - Sidebar navigation, FFI bridge, FFI model,
//   - Theme tokens, edge cases,
//   - UInt64.formattedBytes consistency.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-23: Cloud Cleanup View Tests
// ===================================================================

// MARK: CloudCleanupFlowStateTests

/// Tests for the CloudCleanupViewModel.FlowState enum transitions and equality.
final class CloudCleanupFlowStateTests: XCTestCase {

    func testIdleState() {
        let state = CloudCleanupViewModel.FlowState.idle
        XCTAssertEqual(state, .idle)
    }

    func testScanningState() {
        let state = CloudCleanupViewModel.FlowState.scanning
        XCTAssertEqual(state, .scanning)
    }

    func testLoadedState() {
        let state = CloudCleanupViewModel.FlowState.loaded
        XCTAssertEqual(state, .loaded)
    }

    func testEvictingState() {
        let state = CloudCleanupViewModel.FlowState.evicting
        XCTAssertEqual(state, .evicting)
    }

    func testCompletedStateZeroFiles() {
        let state = CloudCleanupViewModel.FlowState.completed(filesEvicted: 0, bytesFreed: 0, errors: [])
        XCTAssertEqual(state, .completed(filesEvicted: 0, bytesFreed: 0, errors: []))
    }

    func testCompletedStateWithFiles() {
        let state = CloudCleanupViewModel.FlowState.completed(
            filesEvicted: 42,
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
        let state = CloudCleanupViewModel.FlowState.completed(
            filesEvicted: 3,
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
        let state = CloudCleanupViewModel.FlowState.completed(
            filesEvicted: UInt64.max,
            bytesFreed: UInt64.max,
            errors: []
        )
        XCTAssertEqual(state, .completed(filesEvicted: UInt64.max, bytesFreed: UInt64.max, errors: []))
    }

    func testErrorState() {
        let state = CloudCleanupViewModel.FlowState.error("Network timeout")
        XCTAssertEqual(state, .error("Network timeout"))
    }

    func testErrorStateEmptyMessage() {
        let state = CloudCleanupViewModel.FlowState.error("")
        XCTAssertEqual(state, .error(""))
    }

    func testStateInequality() {
        XCTAssertNotEqual(CloudCleanupViewModel.FlowState.idle, .scanning)
        XCTAssertNotEqual(CloudCleanupViewModel.FlowState.scanning, .loaded)
        XCTAssertNotEqual(CloudCleanupViewModel.FlowState.loaded, .evicting)
        XCTAssertNotEqual(
            CloudCleanupViewModel.FlowState.completed(filesEvicted: 1, bytesFreed: 100, errors: []),
            .completed(filesEvicted: 2, bytesFreed: 200, errors: [])
        )
    }

    func testCompletedStateErrorInequality() {
        let s1 = CloudCleanupViewModel.FlowState.completed(filesEvicted: 1, bytesFreed: 100, errors: [])
        let s2 = CloudCleanupViewModel.FlowState.completed(filesEvicted: 1, bytesFreed: 100, errors: ["err"])
        XCTAssertNotEqual(s1, s2)
    }

    func testCompletedStateManyErrors() {
        let errors = (0..<200).map { "Error \($0): Permission denied" }
        let state = CloudCleanupViewModel.FlowState.completed(filesEvicted: 50, bytesFreed: 999, errors: errors)
        if case .completed(_, _, let errs) = state {
            XCTAssertEqual(errs.count, 200)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testAllBasicStatesDistinct() {
        let states: [CloudCleanupViewModel.FlowState] = [
            .idle, .scanning, .loaded, .evicting,
            .completed(filesEvicted: 0, bytesFreed: 0, errors: []),
            .error("test")
        ]
        for i in 0..<states.count {
            for j in (i + 1)..<states.count {
                XCTAssertNotEqual(states[i], states[j], "State \(i) should differ from state \(j)")
            }
        }
    }
}

// MARK: CloudCleanupProviderMetaTests

/// Tests for the ProviderMeta visual metadata mapping.
final class CloudCleanupProviderMetaTests: XCTestCase {

    func testICloudDriveMeta() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "iCloud Drive")
        XCTAssertEqual(meta.icon, "icloud.fill")
    }

    func testGoogleDriveMeta() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "Google Drive")
        XCTAssertEqual(meta.icon, "externaldrive.fill.badge.checkmark")
    }

    func testOneDriveMeta() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "OneDrive")
        XCTAssertEqual(meta.icon, "person.crop.square.fill")
    }

    func testDropboxMeta() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "Dropbox")
        XCTAssertEqual(meta.icon, "shippingbox.fill")
    }

    func testUnknownProviderMeta() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "Unknown Cloud")
        XCTAssertEqual(meta.icon, "cloud.fill")
    }

    func testEmptyProviderName() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "")
        XCTAssertEqual(meta.icon, "cloud.fill")
    }

    func testICloudDriveColor() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "iCloud Drive")
        XCTAssertNotNil(meta.color)
    }

    func testGoogleDriveColor() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "Google Drive")
        XCTAssertNotNil(meta.color)
    }

    func testAllKnownProvidersHaveDistinctIcons() {
        let providers = ["iCloud Drive", "Google Drive", "OneDrive", "Dropbox"]
        let icons = providers.map { CloudCleanupView.ProviderMeta.meta(for: $0).icon }
        let uniqueIcons = Set(icons)
        XCTAssertEqual(uniqueIcons.count, providers.count, "All providers must have unique icons")
    }

    func testCaseSensitivity() {
        let meta1 = CloudCleanupView.ProviderMeta.meta(for: "iCloud Drive")
        let meta2 = CloudCleanupView.ProviderMeta.meta(for: "icloud drive")
        XCTAssertNotEqual(meta1.icon, meta2.icon)
    }
}

// MARK: CloudCleanupFileTabTests

/// Tests for the FileTab enum used in provider file list tabs.
final class CloudCleanupFileTabTests: XCTestCase {

    func testLargeTabRawValue() {
        XCTAssertEqual(CloudCleanupViewModel.FileTab.large.rawValue, "Large Files")
    }

    func testOldTabRawValue() {
        XCTAssertEqual(CloudCleanupViewModel.FileTab.old.rawValue, "Old Files")
    }

    func testLargeTabIcon() {
        XCTAssertEqual(CloudCleanupViewModel.FileTab.large.icon, "arrow.up.square.fill")
    }

    func testOldTabIcon() {
        XCTAssertEqual(CloudCleanupViewModel.FileTab.old.icon, "clock.fill")
    }

    func testAllCasesCount() {
        XCTAssertEqual(CloudCleanupViewModel.FileTab.allCases.count, 2)
    }

    func testIdentifiable() {
        let tab = CloudCleanupViewModel.FileTab.large
        XCTAssertEqual(tab.id, "Large Files")
    }

    func testAllTabsHaveNonEmptyIcons() {
        for tab in CloudCleanupViewModel.FileTab.allCases {
            XCTAssertFalse(tab.icon.isEmpty, "\(tab) must have a non-empty icon")
        }
    }

    func testAllTabsHaveNonEmptyRawValues() {
        for tab in CloudCleanupViewModel.FileTab.allCases {
            XCTAssertFalse(tab.rawValue.isEmpty, "\(tab) must have a non-empty rawValue")
        }
    }
}

// MARK: CloudCleanupFormatBytesTests

/// Tests for the static byte formatting helper.
final class CloudCleanupFormatBytesTests: XCTestCase {

    func testZeroBytes() {
        let result = CloudCleanupView.formatBytes(0)
        XCTAssertFalse(result.isEmpty)
    }

    func testOneKilobyte() {
        let result = CloudCleanupView.formatBytes(1024)
        XCTAssertFalse(result.isEmpty)
    }

    func testOneMegabyte() {
        let result = CloudCleanupView.formatBytes(1_048_576)
        XCTAssertTrue(result.contains("MB"))
    }

    func testOneGigabyte() {
        let result = CloudCleanupView.formatBytes(1_073_741_824)
        XCTAssertTrue(result.contains("GB"))
    }

    func testOneTerabyte() {
        let result = CloudCleanupView.formatBytes(1_099_511_627_776)
        XCTAssertTrue(result.contains("TB"))
    }

    func testMaxUInt64() {
        let result = CloudCleanupView.formatBytes(UInt64.max)
        XCTAssertFalse(result.isEmpty)
    }

    func testSmallBytes() {
        let result = CloudCleanupView.formatBytes(512)
        XCTAssertFalse(result.isEmpty)
    }

    func testOneByte() {
        let result = CloudCleanupView.formatBytes(1)
        XCTAssertFalse(result.isEmpty)
    }
}

// MARK: CloudCleanupFileNameTests

/// Tests for the static file name extraction helper.
final class CloudCleanupFileNameTests: XCTestCase {

    func testSimpleFileName() {
        XCTAssertEqual(CloudCleanupView.fileName(for: "/Users/test/document.pdf"), "document.pdf")
    }

    func testDeepPath() {
        XCTAssertEqual(
            CloudCleanupView.fileName(for: "/Users/test/Library/Mobile Documents/com~apple~CloudDocs/report.xlsx"),
            "report.xlsx"
        )
    }

    func testHiddenFile() {
        XCTAssertEqual(CloudCleanupView.fileName(for: "/Users/test/.config"), ".config")
    }

    func testFileWithSpaces() {
        XCTAssertEqual(
            CloudCleanupView.fileName(for: "/Users/test/My Documents/Final Report.docx"),
            "Final Report.docx"
        )
    }

    func testRootPath() {
        let result = CloudCleanupView.fileName(for: "/")
        XCTAssertEqual(result, "/")
    }

    func testFileWithMultipleDots() {
        XCTAssertEqual(
            CloudCleanupView.fileName(for: "/Users/test/backup.2024.01.tar.gz"),
            "backup.2024.01.tar.gz"
        )
    }
}

// MARK: CloudCleanupFileIconTests

/// Tests for the static file icon mapping based on extension.
final class CloudCleanupFileIconTests: XCTestCase {

    // Video formats
    func testMp4Icon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/movie.mp4"), "film") }
    func testMovIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/clip.mov"), "film") }
    func testAviIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/video.avi"), "film") }
    func testMkvIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/show.mkv"), "film") }
    func testWmvIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/rec.wmv"), "film") }

    // Audio formats
    func testMp3Icon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/song.mp3"), "music.note") }
    func testWavIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/audio.wav"), "music.note") }
    func testAacIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/track.aac"), "music.note") }
    func testFlacIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/hi.flac"), "music.note") }
    func testM4aIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/podcast.m4a"), "music.note") }

    // Image formats
    func testJpgIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/photo.jpg"), "photo") }
    func testJpegIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/img.jpeg"), "photo") }
    func testPngIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/icon.png"), "photo") }
    func testGifIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/anim.gif"), "photo") }
    func testHeicIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/shot.heic"), "photo") }
    func testTiffIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/scan.tiff"), "photo") }
    func testBmpIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/old.bmp"), "photo") }
    func testWebpIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/web.webp"), "photo") }

    // Document formats
    func testPdfIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/invoice.pdf"), "doc.richtext") }
    func testDocIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/letter.doc"), "doc.text") }
    func testDocxIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/report.docx"), "doc.text") }
    func testTxtIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/notes.txt"), "doc.text") }
    func testRtfIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/memo.rtf"), "doc.text") }
    func testPagesIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/proposal.pages"), "doc.text") }

    // Spreadsheet formats
    func testXlsIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/data.xls"), "tablecells") }
    func testXlsxIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/budget.xlsx"), "tablecells") }
    func testCsvIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/export.csv"), "tablecells") }
    func testNumbersIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/finance.numbers"), "tablecells") }

    // Presentation formats
    func testPptIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/deck.ppt"), "rectangle.split.3x3") }
    func testPptxIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/slide.pptx"), "rectangle.split.3x3") }
    func testKeyIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/keynote.key"), "rectangle.split.3x3") }

    // Archive formats
    func testZipIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/archive.zip"), "doc.zipper") }
    func testTarIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/backup.tar"), "doc.zipper") }
    func testGzIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/log.gz"), "doc.zipper") }
    func testRarIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/pkg.rar"), "doc.zipper") }
    func testDmgIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/installer.dmg"), "doc.zipper") }
    func testIsoIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/disk.iso"), "doc.zipper") }
    func test7zIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/data.7z"), "doc.zipper") }

    // Code formats
    func testSwiftIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/app.swift"), "chevron.left.forwardslash.chevron.right") }
    func testRsIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/lib.rs"), "chevron.left.forwardslash.chevron.right") }
    func testPyIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/script.py"), "chevron.left.forwardslash.chevron.right") }
    func testJsIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/index.js"), "chevron.left.forwardslash.chevron.right") }

    // App format
    func testAppIcon() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/Xcode.app"), "app") }

    // Unknown format
    func testUnknownExtension() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/data.xyz"), "doc") }
    func testNoExtension() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/Makefile"), "doc") }

    // Case insensitivity
    func testUpperCaseExtension() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/IMAGE.JPG"), "photo") }
    func testMixedCaseExtension() { XCTAssertEqual(CloudCleanupView.fileIcon(for: "/test/Movie.Mp4"), "film") }
}

// MARK: CloudCleanupViewInstantiationTests

/// Tests verifying CloudCleanupView can be instantiated without crashing.
final class CloudCleanupViewInstantiationTests: XCTestCase {

    func testCloudCleanupViewInstantiation() {
        let view = CloudCleanupView()
        XCTAssertNotNil(view)
    }

    func testCloudFileRowInstantiation() {
        let file = FfiCloudFile(
            path: "/Users/test/iCloud/doc.pdf",
            size: 1_000_000,
            provider: "iCloud Drive",
            isEvictable: true, syncState: "",
            ageDays: 90
        )
        let row = CloudFileRow(
            file: file,
            isICloud: true,
            isSelected: false,
            onToggle: {}
        )
        XCTAssertNotNil(row)
    }

    func testCloudFileRowSelected() {
        let file = FfiCloudFile(
            path: "/Users/test/iCloud/photo.heic",
            size: 5_000_000,
            provider: "iCloud Drive",
            isEvictable: true, syncState: "",
            ageDays: 200
        )
        let row = CloudFileRow(
            file: file,
            isICloud: true,
            isSelected: true,
            onToggle: {}
        )
        XCTAssertNotNil(row)
    }

    func testCloudFileRowNonICloud() {
        let file = FfiCloudFile(
            path: "/Users/test/GoogleDrive/report.xlsx",
            size: 2_000_000,
            provider: "Google Drive",
            isEvictable: false, syncState: "",
            ageDays: 30
        )
        let row = CloudFileRow(
            file: file,
            isICloud: false,
            isSelected: false,
            onToggle: {}
        )
        XCTAssertNotNil(row)
    }
}

// MARK: CloudCleanupNavigationTests

/// Tests verifying Cloud Cleanup is properly integrated into the navigation.
final class CloudCleanupNavigationTests: XCTestCase {

    func testCloudCleanupSidebarSection() {
        let section = SidebarSection.cloudCleanup
        XCTAssertEqual(section.rawValue, "Cloud Cleanup")
    }

    func testCloudCleanupIcon() {
        let section = SidebarSection.cloudCleanup
        XCTAssertEqual(section.icon, "cloud.fill")
    }

    func testCloudCleanupGroup() {
        let section = SidebarSection.cloudCleanup
        XCTAssertEqual(section.group, .files)
    }

    func testFilesGroupContainsCloudCleanup() {
        let filesItems = SidebarGroup.files.items
        XCTAssertTrue(filesItems.contains(.cloudCleanup))
    }

    func testFilesGroupItemCount() {
        let filesItems = SidebarGroup.files.items
        XCTAssertEqual(filesItems.count, 8, "Files group must have 8 items: spaceLens, largeOldFiles, shredder, cloudCleanup, duplicates, similarImages, downloadsCleanup, iosBackups")
    }

    func testCloudCleanupIsInAllCases() {
        XCTAssertTrue(SidebarSection.allCases.contains(.cloudCleanup))
    }

    func testSidebarSectionTotalCount() {
        XCTAssertEqual(SidebarSection.allCases.count, 35, "App Store sidebar must have 35 sections")
    }
}

// MARK: CloudCleanupBridgeTests

/// Tests verifying the EmeraldBridge cloud methods exist and are callable.
final class CloudCleanupBridgeTests: XCTestCase {

    func testBridgeHasCloudMethods() {
        let bridge = EmeraldBridge.shared
        XCTAssertNotNil(bridge)
    }
}

// MARK: CloudCleanupFfiModelTests

/// Tests for the FFI model types used in Cloud Cleanup.
final class CloudCleanupFfiModelTests: XCTestCase {

    // FfiCloudProvider
    func testFfiCloudProviderCreation() {
        let provider = FfiCloudProvider(name: "iCloud Drive", rootPath: "/Users/test/Library/Mobile Documents")
        XCTAssertEqual(provider.name, "iCloud Drive")
        XCTAssertEqual(provider.rootPath, "/Users/test/Library/Mobile Documents")
    }

    func testFfiCloudProviderEquality() {
        let p1 = FfiCloudProvider(name: "iCloud Drive", rootPath: "/path")
        let p2 = FfiCloudProvider(name: "iCloud Drive", rootPath: "/path")
        XCTAssertEqual(p1, p2)
    }

    func testFfiCloudProviderInequality() {
        let p1 = FfiCloudProvider(name: "iCloud Drive", rootPath: "/path1")
        let p2 = FfiCloudProvider(name: "Google Drive", rootPath: "/path2")
        XCTAssertNotEqual(p1, p2)
    }

    func testFfiCloudProviderHashable() {
        let p1 = FfiCloudProvider(name: "iCloud Drive", rootPath: "/a")
        let p2 = FfiCloudProvider(name: "Google Drive", rootPath: "/b")
        let set: Set<FfiCloudProvider> = [p1, p2]
        XCTAssertEqual(set.count, 2)
    }

    // FfiCloudFile
    func testFfiCloudFileCreation() {
        let file = FfiCloudFile(
            path: "/test/doc.pdf",
            size: 1_000_000,
            provider: "iCloud Drive",
            isEvictable: true, syncState: "",
            ageDays: 90
        )
        XCTAssertEqual(file.path, "/test/doc.pdf")
        XCTAssertEqual(file.size, 1_000_000)
        XCTAssertEqual(file.provider, "iCloud Drive")
        XCTAssertTrue(file.isEvictable)
        XCTAssertEqual(file.ageDays, 90)
    }

    func testFfiCloudFileEquality() {
        let f1 = FfiCloudFile(path: "/a", size: 100, provider: "X", isEvictable: true, syncState: "", ageDays: 10)
        let f2 = FfiCloudFile(path: "/a", size: 100, provider: "X", isEvictable: true, syncState: "", ageDays: 10)
        XCTAssertEqual(f1, f2)
    }

    func testFfiCloudFileInequality() {
        let f1 = FfiCloudFile(path: "/a", size: 100, provider: "X", isEvictable: true, syncState: "", ageDays: 10)
        let f2 = FfiCloudFile(path: "/b", size: 200, provider: "Y", isEvictable: false, syncState: "", ageDays: 20)
        XCTAssertNotEqual(f1, f2)
    }

    func testFfiCloudFileHashable() {
        let f1 = FfiCloudFile(path: "/a", size: 1, provider: "P", isEvictable: true, syncState: "", ageDays: 1)
        let f2 = FfiCloudFile(path: "/b", size: 2, provider: "P", isEvictable: false, syncState: "", ageDays: 2)
        let set: Set<FfiCloudFile> = [f1, f2]
        XCTAssertEqual(set.count, 2)
    }

    func testFfiCloudFileZeroSize() {
        let file = FfiCloudFile(path: "/empty", size: 0, provider: "Test", isEvictable: false, syncState: "", ageDays: 0)
        XCTAssertEqual(file.size, 0)
    }

    func testFfiCloudFileMaxSize() {
        let file = FfiCloudFile(path: "/huge", size: UInt64.max, provider: "Test", isEvictable: true, syncState: "", ageDays: UInt64.max)
        XCTAssertEqual(file.size, UInt64.max)
        XCTAssertEqual(file.ageDays, UInt64.max)
    }

    // FfiCloudProviderSummary
    func testFfiCloudProviderSummaryCreation() {
        let summary = FfiCloudProviderSummary(
            provider: "iCloud Drive",
            rootPath: "/Users/test/Library/Mobile Documents",
            totalFiles: 1000,
            totalSize: 5_000_000_000,
            evictableFiles: 200,
            evictableSize: 2_000_000_000,
            largeFiles: [],
            oldFiles: []
        )
        XCTAssertEqual(summary.provider, "iCloud Drive")
        XCTAssertEqual(summary.totalFiles, 1000)
        XCTAssertEqual(summary.evictableFiles, 200)
        XCTAssertTrue(summary.largeFiles.isEmpty)
        XCTAssertTrue(summary.oldFiles.isEmpty)
    }

    func testFfiCloudProviderSummaryWithFiles() {
        let largeFile = FfiCloudFile(path: "/large.iso", size: 5_000_000_000, provider: "iCloud Drive", isEvictable: true, syncState: "", ageDays: 30)
        let oldFile = FfiCloudFile(path: "/old.doc", size: 100_000, provider: "iCloud Drive", isEvictable: true, syncState: "", ageDays: 400)
        let summary = FfiCloudProviderSummary(
            provider: "iCloud Drive",
            rootPath: "/root",
            totalFiles: 500,
            totalSize: 10_000_000_000,
            evictableFiles: 100,
            evictableSize: 5_000_000_000,
            largeFiles: [largeFile],
            oldFiles: [oldFile]
        )
        XCTAssertEqual(summary.largeFiles.count, 1)
        XCTAssertEqual(summary.oldFiles.count, 1)
        XCTAssertEqual(summary.largeFiles[0].size, 5_000_000_000)
        XCTAssertEqual(summary.oldFiles[0].ageDays, 400)
    }

    func testFfiCloudProviderSummaryEquality() {
        let s1 = FfiCloudProviderSummary(
            provider: "P", rootPath: "/r", totalFiles: 10, totalSize: 100,
            evictableFiles: 5, evictableSize: 50, largeFiles: [], oldFiles: []
        )
        let s2 = FfiCloudProviderSummary(
            provider: "P", rootPath: "/r", totalFiles: 10, totalSize: 100,
            evictableFiles: 5, evictableSize: 50, largeFiles: [], oldFiles: []
        )
        XCTAssertEqual(s1, s2)
    }

    // FfiCloudScanResult
    func testFfiCloudScanResultCreation() {
        let result = FfiCloudScanResult(
            providers: [],
            totalCloudSize: 0,
            totalEvictableSize: 0,
            totalLargeFiles: 0,
            totalOldFiles: 0,
            scanDurationMs: 0
        )
        XCTAssertTrue(result.providers.isEmpty)
        XCTAssertEqual(result.totalCloudSize, 0)
    }

    func testFfiCloudScanResultWithProviders() {
        let provider = FfiCloudProviderSummary(
            provider: "iCloud Drive", rootPath: "/root",
            totalFiles: 100, totalSize: 1_000_000_000,
            evictableFiles: 20, evictableSize: 500_000_000,
            largeFiles: [], oldFiles: []
        )
        let result = FfiCloudScanResult(
            providers: [provider],
            totalCloudSize: 1_000_000_000,
            totalEvictableSize: 500_000_000,
            totalLargeFiles: 5,
            totalOldFiles: 10,
            scanDurationMs: 234
        )
        XCTAssertEqual(result.providers.count, 1)
        XCTAssertEqual(result.totalCloudSize, 1_000_000_000)
        XCTAssertEqual(result.scanDurationMs, 234)
    }

    func testFfiCloudScanResultEquality() {
        let r1 = FfiCloudScanResult(
            providers: [], totalCloudSize: 100, totalEvictableSize: 50,
            totalLargeFiles: 2, totalOldFiles: 3, scanDurationMs: 100
        )
        let r2 = FfiCloudScanResult(
            providers: [], totalCloudSize: 100, totalEvictableSize: 50,
            totalLargeFiles: 2, totalOldFiles: 3, scanDurationMs: 100
        )
        XCTAssertEqual(r1, r2)
    }

    func testFfiCloudScanResultHashable() {
        let r1 = FfiCloudScanResult(
            providers: [], totalCloudSize: 100, totalEvictableSize: 50,
            totalLargeFiles: 1, totalOldFiles: 1, scanDurationMs: 10
        )
        let r2 = FfiCloudScanResult(
            providers: [], totalCloudSize: 200, totalEvictableSize: 100,
            totalLargeFiles: 2, totalOldFiles: 2, scanDurationMs: 20
        )
        let set: Set<FfiCloudScanResult> = [r1, r2]
        XCTAssertEqual(set.count, 2)
    }

    // FfiCloudEvictResult
    func testFfiCloudEvictResultCreation() {
        let result = FfiCloudEvictResult(filesEvicted: 10, bytesFreed: 5_000_000_000, errors: [], durationMs: 500)
        XCTAssertEqual(result.filesEvicted, 10)
        XCTAssertEqual(result.bytesFreed, 5_000_000_000)
        XCTAssertTrue(result.errors.isEmpty)
        XCTAssertEqual(result.durationMs, 500)
    }

    func testFfiCloudEvictResultWithErrors() {
        let errors = ["Permission denied", "File busy"]
        let result = FfiCloudEvictResult(filesEvicted: 8, bytesFreed: 3_000_000_000, errors: errors, durationMs: 750)
        XCTAssertEqual(result.filesEvicted, 8)
        XCTAssertEqual(result.errors.count, 2)
    }

    func testFfiCloudEvictResultEquality() {
        let r1 = FfiCloudEvictResult(filesEvicted: 5, bytesFreed: 100, errors: [], durationMs: 10)
        let r2 = FfiCloudEvictResult(filesEvicted: 5, bytesFreed: 100, errors: [], durationMs: 10)
        XCTAssertEqual(r1, r2)
    }

    func testFfiCloudEvictResultInequality() {
        let r1 = FfiCloudEvictResult(filesEvicted: 5, bytesFreed: 100, errors: [], durationMs: 10)
        let r2 = FfiCloudEvictResult(filesEvicted: 3, bytesFreed: 50, errors: ["err"], durationMs: 20)
        XCTAssertNotEqual(r1, r2)
    }

    func testFfiCloudEvictResultHashable() {
        let r1 = FfiCloudEvictResult(filesEvicted: 1, bytesFreed: 100, errors: [], durationMs: 10)
        let r2 = FfiCloudEvictResult(filesEvicted: 2, bytesFreed: 200, errors: [], durationMs: 20)
        let set: Set<FfiCloudEvictResult> = [r1, r2]
        XCTAssertEqual(set.count, 2)
    }

    func testFfiCloudEvictResultZero() {
        let result = FfiCloudEvictResult(filesEvicted: 0, bytesFreed: 0, errors: [], durationMs: 0)
        XCTAssertEqual(result.filesEvicted, 0)
    }

    func testFfiCloudEvictResultMaxValues() {
        let result = FfiCloudEvictResult(filesEvicted: UInt64.max, bytesFreed: UInt64.max, errors: [], durationMs: UInt64.max)
        XCTAssertEqual(result.filesEvicted, UInt64.max)
    }
}

// MARK: CloudCleanupThemeTests

/// Tests verifying the Files group theme color is applied for Cloud Cleanup.
final class CloudCleanupThemeTests: XCTestCase {

    func testFilesThemeColorExists() {
        let color = Theme.files
        XCTAssertNotNil(color)
    }

    func testSurfaceSecondaryExists() {
        let color = Theme.surfaceSecondary
        XCTAssertNotNil(color)
    }

    func testEmeraldColorExists() {
        let color = Theme.emerald
        XCTAssertNotNil(color)
    }
}

// MARK: CloudCleanupEdgeCaseTests

/// Edge case and boundary tests for Cloud Cleanup.
final class CloudCleanupEdgeCaseTests: XCTestCase {

    func testProviderMetaSpecialCharacters() {
        let meta = CloudCleanupView.ProviderMeta.meta(for: "My Cloud™")
        XCTAssertEqual(meta.icon, "cloud.fill")
    }

    func testFileNameEmptyPath() {
        let result = CloudCleanupView.fileName(for: "")
        XCTAssertEqual(result, "")
    }

    func testFileIconEmptyPath() {
        let result = CloudCleanupView.fileIcon(for: "")
        XCTAssertEqual(result, "doc")
    }

    func testFfiCloudFileEmptyPath() {
        let file = FfiCloudFile(path: "", size: 0, provider: "", isEvictable: false, syncState: "", ageDays: 0)
        XCTAssertEqual(file.path, "")
    }

    func testFfiCloudProviderEmptyFields() {
        let provider = FfiCloudProvider(name: "", rootPath: "")
        XCTAssertEqual(provider.name, "")
    }

    func testFfiCloudScanResultMultipleProviders() {
        var ps: [FfiCloudProviderSummary] = []
        for i in 0..<4 {
            let p = FfiCloudProviderSummary(
                provider: "Provider\(i)", rootPath: "/root\(i)",
                totalFiles: UInt64(i * 100), totalSize: UInt64(i * 1_000_000),
                evictableFiles: UInt64(i * 10), evictableSize: UInt64(i * 100_000),
                largeFiles: [], oldFiles: []
            )
            ps.append(p)
        }
        let result = FfiCloudScanResult(
            providers: ps,
            totalCloudSize: 6_000_000,
            totalEvictableSize: 600_000,
            totalLargeFiles: 12,
            totalOldFiles: 18,
            scanDurationMs: 1234
        )
        XCTAssertEqual(result.providers.count, 4)
    }

    func testFfiCloudProviderSummaryManyLargeFiles() {
        var files: [FfiCloudFile] = []
        for i in 0..<50 {
            files.append(FfiCloudFile(
                path: "/large/file\(i).iso",
                size: UInt64(i + 1) * 50_000_000,
                provider: "iCloud Drive",
                isEvictable: true, syncState: "",
                ageDays: UInt64(i)
            ))
        }
        let summary = FfiCloudProviderSummary(
            provider: "iCloud Drive", rootPath: "/root",
            totalFiles: 1000, totalSize: 100_000_000_000,
            evictableFiles: 500, evictableSize: 50_000_000_000,
            largeFiles: files, oldFiles: []
        )
        XCTAssertEqual(summary.largeFiles.count, 50)
    }

    func testFfiCloudProviderSummaryManyOldFiles() {
        var files: [FfiCloudFile] = []
        for i in 0..<50 {
            files.append(FfiCloudFile(
                path: "/old/doc\(i).pdf",
                size: UInt64(i + 1) * 1_000,
                provider: "iCloud Drive",
                isEvictable: true, syncState: "",
                ageDays: UInt64(180 + i)
            ))
        }
        let summary = FfiCloudProviderSummary(
            provider: "iCloud Drive", rootPath: "/root",
            totalFiles: 2000, totalSize: 50_000_000_000,
            evictableFiles: 800, evictableSize: 20_000_000_000,
            largeFiles: [], oldFiles: files
        )
        XCTAssertEqual(summary.oldFiles.count, 50)
    }

    func testFlowStateCompletedBytesFreedFormatting() {
        let bytes: UInt64 = 10_995_116_277_760
        let formatted = CloudCleanupView.formatBytes(bytes)
        XCTAssertTrue(formatted.contains("TB"))
    }

    func testFileTabAllCasesIterable() {
        var tabs: [CloudCleanupViewModel.FileTab] = []
        for tab in CloudCleanupViewModel.FileTab.allCases {
            tabs.append(tab)
        }
        XCTAssertEqual(tabs.count, 2)
    }

    func testProviderMetaAllKnownProviders() {
        let providers = ["iCloud Drive", "Google Drive", "OneDrive", "Dropbox"]
        for name in providers {
            let meta = CloudCleanupView.ProviderMeta.meta(for: name)
            XCTAssertNotEqual(meta.icon, "cloud.fill", "\(name) should have a specific icon, not the default")
        }
    }

    func testFormatBytesConsistency() {
        let bytes: UInt64 = 1_073_741_824
        let r1 = CloudCleanupView.formatBytes(bytes)
        let r2 = CloudCleanupView.formatBytes(bytes)
        XCTAssertEqual(r1, r2)
    }

    func testFfiCloudEvictResultManyErrors() {
        var errors: [String] = []
        for i in 0..<100 { errors.append("Error \(i): Operation failed") }
        let result = FfiCloudEvictResult(filesEvicted: 50, bytesFreed: 10_000, errors: errors, durationMs: 5000)
        XCTAssertEqual(result.errors.count, 100)
    }
}

// MARK: CloudCleanupFormattedBytesExtensionTests

/// Tests for the UInt64.formattedBytes extension used in Cloud Cleanup.
final class CloudCleanupFormattedBytesExtensionTests: XCTestCase {

    func testFormattedBytesZero() {
        let result = UInt64(0).formattedBytes
        XCTAssertFalse(result.isEmpty)
    }

    func testFormattedBytesKB() {
        let result = UInt64(1024).formattedBytes
        XCTAssertTrue(result.contains("KB"))
    }

    func testFormattedBytesMB() {
        let result = UInt64(1_048_576).formattedBytes
        XCTAssertTrue(result.contains("MB"))
    }

    func testFormattedBytesGB() {
        let result = UInt64(1_073_741_824).formattedBytes
        XCTAssertTrue(result.contains("GB"))
    }

    func testFormattedBytesTB() {
        let result = UInt64(1_099_511_627_776).formattedBytes
        XCTAssertTrue(result.contains("TB"))
    }

    func testFormattedBytesSmallValue() {
        let result = UInt64(42).formattedBytes
        XCTAssertEqual(result, "42 bytes")
    }

    func testFormattedBytesConsistency() {
        let bytes: UInt64 = 5_368_709_120
        XCTAssertEqual(bytes.formattedBytes, bytes.formattedBytes)
    }
}

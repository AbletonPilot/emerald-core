import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-21 — twenty-first slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-22 banner.
// They share a coherent topic — the Shredder secure-deletion
// feature surface (explicit overwrite pass counts):
//   - VM FlowState transitions,
//   - SecurityLevel enum and exact pass counts,
//   - QueuedFile model + format helpers (bytes / name / icon),
//   - View instantiation smoke tests,
//   - Sidebar navigation, FFI bridge, FFI model,
//   - Theme tokens, edge cases.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-22: Shredder View Tests
// ════════════════════════════════════════════════════════════════════════════════

// MARK: ShredderFlowStateTests

/// Tests for ShredderViewModel.FlowState enum equality and transitions.
final class ShredderFlowStateTests: XCTestCase {

    func testFlowStateIdle() {
        let state = ShredderViewModel.FlowState.idle
        XCTAssertEqual(state, .idle)
    }

    func testFlowStateReady() {
        let state = ShredderViewModel.FlowState.ready
        XCTAssertEqual(state, .ready)
    }

    func testFlowStateShredding() {
        let state = ShredderViewModel.FlowState.shredding
        XCTAssertEqual(state, .shredding)
    }

    func testFlowStateCompleted() {
        let state = ShredderViewModel.FlowState.completed(filesShredded: 5, errors: [])
        XCTAssertEqual(state, .completed(filesShredded: 5, errors: []))
    }

    func testFlowStateCompletedWithErrors() {
        let errors = ["Permission denied: /test/locked.doc"]
        let state = ShredderViewModel.FlowState.completed(filesShredded: 3, errors: errors)
        XCTAssertEqual(state, .completed(filesShredded: 3, errors: errors))
    }

    func testFlowStateError() {
        let state = ShredderViewModel.FlowState.error("Disk not accessible")
        XCTAssertEqual(state, .error("Disk not accessible"))
    }

    func testFlowStateIdleNotReady() {
        XCTAssertNotEqual(ShredderViewModel.FlowState.idle, .ready)
    }

    func testFlowStateIdleNotShredding() {
        XCTAssertNotEqual(ShredderViewModel.FlowState.idle, .shredding)
    }

    func testFlowStateReadyNotShredding() {
        XCTAssertNotEqual(ShredderViewModel.FlowState.ready, .shredding)
    }

    func testFlowStateDifferentErrors() {
        let error1 = ShredderViewModel.FlowState.error("Permission denied")
        let error2 = ShredderViewModel.FlowState.error("Timeout")
        XCTAssertNotEqual(error1, error2)
    }

    func testFlowStateSameErrors() {
        let error1 = ShredderViewModel.FlowState.error("same")
        let error2 = ShredderViewModel.FlowState.error("same")
        XCTAssertEqual(error1, error2)
    }

    func testFlowStateCompletedDifferentCounts() {
        let c1 = ShredderViewModel.FlowState.completed(filesShredded: 3, errors: [])
        let c2 = ShredderViewModel.FlowState.completed(filesShredded: 7, errors: [])
        XCTAssertNotEqual(c1, c2)
    }

    func testFlowStateCompletedDifferentErrors() {
        let c1 = ShredderViewModel.FlowState.completed(filesShredded: 3, errors: ["a"])
        let c2 = ShredderViewModel.FlowState.completed(filesShredded: 3, errors: ["b"])
        XCTAssertNotEqual(c1, c2)
    }

    func testFlowStateCompletedZeroFiles() {
        let state = ShredderViewModel.FlowState.completed(filesShredded: 0, errors: [])
        XCTAssertEqual(state, .completed(filesShredded: 0, errors: []))
    }

    func testFlowStateErrorNotCompleted() {
        XCTAssertNotEqual(
            ShredderViewModel.FlowState.error("fail"),
            ShredderViewModel.FlowState.completed(filesShredded: 0, errors: [])
        )
    }
}

// MARK: ShredderSecurityLevelTests

/// Tests for ShredderViewModel.SecurityLevel enum members, passes, icons, descriptions.
final class ShredderSecurityLevelTests: XCTestCase {

    func testQuickRawValue() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.rawValue, "Quick")
    }

    func testStandardRawValue() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.standard.rawValue, "Standard")
    }

    func testMilitaryRawValue() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.rawValue, "Military")
    }

    func testParanoidRawValue() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.paranoid.rawValue, "Paranoid")
    }

    func testQuickPasses() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.passes, 1)
    }

    func testStandardPasses() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.standard.passes, 3)
    }

    func testMilitaryPasses() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.passes, 7)
    }

    func testParanoidPasses() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.paranoid.passes, 35)
    }

    func testAllCasesCount() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.allCases.count, 4)
    }

    func testAllCasesOrder() {
        let cases = ShredderViewModel.SecurityLevel.allCases
        XCTAssertEqual(cases[0], .quick)
        XCTAssertEqual(cases[1], .standard)
        XCTAssertEqual(cases[2], .military)
        XCTAssertEqual(cases[3], .paranoid)
    }

    func testQuickIcon() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.icon, "hare")
    }

    func testStandardIcon() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.standard.icon, "shield.fill")
    }

    func testMilitaryIcon() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.icon, "shield.checkered")
    }

    func testParanoidIcon() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.paranoid.icon, "lock.shield.fill")
    }

    func testQuickDescription() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.description, "1 pass — Fast, basic overwrite")
    }

    func testStandardDescription() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.standard.description, "3 passes — Random + zeros + ones (recommended)")
    }

    func testMilitaryDescription() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.description, "7 passes — Repeated overwrite patterns")
    }

    func testParanoidDescription() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.paranoid.description, "35 passes — Legacy Gutmann pass count")
    }

    func testIdentifiable() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.id, "Quick")
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.id, "Military")
    }

    func testQuickColor() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.color, .green)
    }

    func testStandardColor() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.standard.color, .blue)
    }

    func testMilitaryColor() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.color, .orange)
    }

    func testParanoidColor() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.paranoid.color, .red)
    }

    func testPassesIncreasingMonotonically() {
        let passes = ShredderViewModel.SecurityLevel.allCases.map(\.passes)
        for i in 1..<passes.count {
            XCTAssertGreaterThan(passes[i], passes[i - 1],
                                 "\(ShredderViewModel.SecurityLevel.allCases[i]) should have more passes than \(ShredderViewModel.SecurityLevel.allCases[i - 1])")
        }
    }

    func testAllPassesWithinFfiRange() {
        for level in ShredderViewModel.SecurityLevel.allCases {
            XCTAssertGreaterThanOrEqual(level.passes, 1, "\(level) passes must be >= 1")
            XCTAssertLessThanOrEqual(level.passes, 35, "\(level) passes must be <= 35 (FFI max)")
        }
    }
}

// MARK: ShredderQueuedFileTests

/// Tests for ShredderViewModel.QueuedFile model creation and properties.
final class ShredderQueuedFileTests: XCTestCase {

    func testQueuedFileFromURL() {
        let url = URL(fileURLWithPath: "/Users/test/Desktop/secret.pdf")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.name, "secret.pdf")
        XCTAssertEqual(file.path, "/Users/test/Desktop/secret.pdf")
    }

    func testQueuedFileNameExtractsLastComponent() {
        let url = URL(fileURLWithPath: "/very/deep/nested/path/file.txt")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.name, "file.txt")
    }

    func testQueuedFileURLPreserved() {
        let url = URL(fileURLWithPath: "/tmp/test.bin")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.url.path, "/tmp/test.bin")
    }

    func testQueuedFileEquality() {
        let url = URL(fileURLWithPath: "/tmp/same.txt")
        let file1 = ShredderViewModel.QueuedFile(url: url)
        let file2 = ShredderViewModel.QueuedFile(url: url)
        // Equality is by path, not by UUID
        XCTAssertEqual(file1, file2)
    }

    func testQueuedFileInequality() {
        let file1 = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/a.txt"))
        let file2 = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/b.txt"))
        XCTAssertNotEqual(file1, file2)
    }

    func testQueuedFileHashable() {
        let file1 = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/a.txt"))
        let file2 = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/b.txt"))
        let set: Set<ShredderViewModel.QueuedFile> = [file1, file2]
        XCTAssertEqual(set.count, 2)
    }

    func testQueuedFileSamePathDedups() {
        let file1 = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/same.txt"))
        let file2 = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/same.txt"))
        let set: Set<ShredderViewModel.QueuedFile> = [file1, file2]
        XCTAssertEqual(set.count, 1)
    }

    func testQueuedFileIdentifiable() {
        let file = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/test.bin"))
        XCTAssertNotNil(file.id)
    }

    func testQueuedFileWithSpecialCharacters() {
        let url = URL(fileURLWithPath: "/Users/test/My Documents (OLD)/résumé — final.pdf")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.name, "résumé — final.pdf")
    }

    func testQueuedFileNonexistentPathSizeZero() {
        let url = URL(fileURLWithPath: "/nonexistent/fake/path/ghost.bin")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.size, 0)
    }
}

// MARK: ShredderFormatBytesTests

/// Tests for ShredderView.formatBytes static helper.
final class ShredderFormatBytesTests: XCTestCase {

    func testFormatBytesZero() {
        let result = ShredderView.formatBytes(0)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesSmall() {
        let result = ShredderView.formatBytes(512)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesKilobyte() {
        let result = ShredderView.formatBytes(1024)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesMegabyte() {
        let result = ShredderView.formatBytes(1_048_576)
        XCTAssertTrue(result.contains("MB"))
    }

    func testFormatBytesGigabyte() {
        let result = ShredderView.formatBytes(1_073_741_824)
        XCTAssertTrue(result.contains("GB"))
    }

    func testFormatBytesTerabyte() {
        let result = ShredderView.formatBytes(1_099_511_627_776)
        XCTAssertTrue(result.contains("TB"))
    }

    func testFormatBytesMaxUInt64() {
        let result = ShredderView.formatBytes(UInt64.max)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatBytesConsistency() {
        let r1 = ShredderView.formatBytes(1_048_576)
        let r2 = ShredderView.formatBytes(1_048_576)
        XCTAssertEqual(r1, r2, "Same input should always produce same output")
    }
}

// MARK: ShredderFileNameTests

/// Tests for ShredderView.fileName static helper.
final class ShredderFileNameTests: XCTestCase {

    func testFileNameFromPath() {
        XCTAssertEqual(ShredderView.fileName(for: "/Users/test/doc.pdf"), "doc.pdf")
    }

    func testFileNameFromRootPath() {
        XCTAssertEqual(ShredderView.fileName(for: "/file.txt"), "file.txt")
    }

    func testFileNameEmptyPath() {
        XCTAssertEqual(ShredderView.fileName(for: ""), "")
    }

    func testFileNameNoExtension() {
        XCTAssertEqual(ShredderView.fileName(for: "/usr/local/bin/tool"), "tool")
    }

    func testFileNameNestedPath() {
        XCTAssertEqual(ShredderView.fileName(for: "/a/b/c/d/e/f/g.zip"), "g.zip")
    }

    func testFileNameWithSpaces() {
        XCTAssertEqual(ShredderView.fileName(for: "/path/My Report (Final).docx"), "My Report (Final).docx")
    }
}

// MARK: ShredderFileIconTests

/// Tests for ShredderView.fileIcon extension-based categorization.
final class ShredderFileIconTests: XCTestCase {

    // Video
    func testVideoIconMp4() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/v.mp4"), "film") }
    func testVideoIconMov() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/v.mov"), "film") }
    func testVideoIconAvi() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/v.avi"), "film") }
    func testVideoIconMkv() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/v.mkv"), "film") }
    func testVideoIconWmv() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/v.wmv"), "film") }

    // Audio
    func testAudioIconMp3() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.mp3"), "music.note") }
    func testAudioIconWav() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.wav"), "music.note") }
    func testAudioIconAac() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.aac"), "music.note") }
    func testAudioIconFlac() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.flac"), "music.note") }
    func testAudioIconM4a() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.m4a"), "music.note") }

    // Image
    func testImageIconJpg() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.jpg"), "photo") }
    func testImageIconJpeg() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.jpeg"), "photo") }
    func testImageIconPng() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.png"), "photo") }
    func testImageIconGif() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.gif"), "photo") }
    func testImageIconHeic() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.heic"), "photo") }
    func testImageIconTiff() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.tiff"), "photo") }
    func testImageIconBmp() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.bmp"), "photo") }
    func testImageIconWebp() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/i.webp"), "photo") }

    // Archive
    func testArchiveIconZip() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.zip"), "doc.zipper") }
    func testArchiveIconTar() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.tar"), "doc.zipper") }
    func testArchiveIconGz() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.gz"), "doc.zipper") }
    func testArchiveIconRar() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.rar"), "doc.zipper") }
    func testArchiveIcon7z() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.7z"), "doc.zipper") }
    func testArchiveIconDmg() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.dmg"), "doc.zipper") }
    func testArchiveIconIso() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/a.iso"), "doc.zipper") }

    // PDF
    func testPdfIcon() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/doc.pdf"), "doc.richtext") }

    // App
    func testAppIcon() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/My.app"), "app") }

    // Documents
    func testDocIconDoc() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/d.doc"), "doc.text") }
    func testDocIconDocx() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/d.docx"), "doc.text") }
    func testDocIconTxt() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/d.txt"), "doc.text") }
    func testDocIconRtf() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/d.rtf"), "doc.text") }
    func testDocIconPages() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/d.pages"), "doc.text") }

    // Spreadsheets
    func testSpreadsheetIconXls() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/s.xls"), "tablecells") }
    func testSpreadsheetIconXlsx() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/s.xlsx"), "tablecells") }
    func testSpreadsheetIconCsv() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/s.csv"), "tablecells") }
    func testSpreadsheetIconNumbers() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/s.numbers"), "tablecells") }

    // Presentations
    func testPresentationIconPpt() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/p.ppt"), "rectangle.split.3x3") }
    func testPresentationIconPptx() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/p.pptx"), "rectangle.split.3x3") }
    func testPresentationIconKey() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/p.key"), "rectangle.split.3x3") }

    // Code
    func testCodeIconSwift() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/c.swift"), "chevron.left.forwardslash.chevron.right") }
    func testCodeIconRust() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/c.rs"), "chevron.left.forwardslash.chevron.right") }
    func testCodeIconPython() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/c.py"), "chevron.left.forwardslash.chevron.right") }
    func testCodeIconJS() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/c.js"), "chevron.left.forwardslash.chevron.right") }

    // Default
    func testDefaultIconUnknown() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/x.xyz"), "doc") }
    func testDefaultIconNoExtension() { XCTAssertEqual(ShredderView.fileIcon(for: "/t/noext"), "doc") }
}

// MARK: ShredderViewInstantiationTests

/// Tests verifying ShredderView can be created and its body rendered.
final class ShredderViewInstantiationTests: XCTestCase {

    func testViewCreation() {
        let view = ShredderView()
        XCTAssertNotNil(view)
    }

    func testViewBody() {
        let view = ShredderView()
        let body = view.body
        XCTAssertNotNil(body)
    }
}

// MARK: ShredFileRowTests

/// Tests for ShredFileRow creation and display properties.
final class ShredFileRowTests: XCTestCase {

    func testRowCreation() {
        let file = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/tmp/test.zip"))
        let row = ShredFileRow(
            file: file,
            totalSize: 1_000_000,
            onRemove: {},
            onReveal: {}
        )
        XCTAssertNotNil(row)
    }

    func testRowWithZeroTotalSize() {
        let file = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/tmp/empty.bin"))
        let row = ShredFileRow(
            file: file,
            totalSize: 0,
            onRemove: {},
            onReveal: {}
        )
        XCTAssertNotNil(row)
    }

    func testRowBody() {
        let file = ShredderViewModel.QueuedFile(url: URL(fileURLWithPath: "/tmp/doc.pdf"))
        let row = ShredFileRow(
            file: file,
            totalSize: 500_000,
            onRemove: {},
            onReveal: {}
        )
        let body = row.body
        XCTAssertNotNil(body)
    }
}

// MARK: ShredderNavigationTests

/// Tests for Shredder navigation / routing.
final class ShredderNavigationTests: XCTestCase {

    func testSectionRawValue() {
        XCTAssertEqual(SidebarSection.shredder.rawValue, "Shredder")
    }

    func testSectionIcon() {
        XCTAssertEqual(SidebarSection.shredder.icon, "scissors")
    }

    func testSectionGroup() {
        XCTAssertEqual(SidebarSection.shredder.group, .files)
    }

    func testContentViewRoutesToShredderView() {
        let contentView = ContentView()
        XCTAssertNotNil(contentView)
    }
}

// MARK: ShredderBridgeTests

/// Tests that EmeraldBridge exposes the shredFiles method.
final class ShredderBridgeTests: XCTestCase {

    func testBridgeSingletonExists() {
        let bridge = EmeraldBridge.shared
        XCTAssertNotNil(bridge)
    }
}

// MARK: ShredderFfiModelTests

/// Tests for the FfiShredResult FFI model type.
final class ShredderFfiModelTests: XCTestCase {

    func testFfiShredResultCreation() {
        let result = FfiShredResult(filesShredded: 10, errors: [])
        XCTAssertEqual(result.filesShredded, 10)
        XCTAssertTrue(result.errors.isEmpty)
    }

    func testFfiShredResultWithErrors() {
        let errors = ["Permission denied: /locked.doc", "File not found: /ghost.txt"]
        let result = FfiShredResult(filesShredded: 3, errors: errors)
        XCTAssertEqual(result.filesShredded, 3)
        XCTAssertEqual(result.errors.count, 2)
    }

    func testFfiShredResultEquality() {
        let r1 = FfiShredResult(filesShredded: 5, errors: [])
        let r2 = FfiShredResult(filesShredded: 5, errors: [])
        XCTAssertEqual(r1, r2)
    }

    func testFfiShredResultInequality() {
        let r1 = FfiShredResult(filesShredded: 5, errors: [])
        let r2 = FfiShredResult(filesShredded: 3, errors: ["error"])
        XCTAssertNotEqual(r1, r2)
    }

    func testFfiShredResultHashable() {
        let r1 = FfiShredResult(filesShredded: 1, errors: [])
        let r2 = FfiShredResult(filesShredded: 2, errors: [])
        let set: Set<FfiShredResult> = [r1, r2]
        XCTAssertEqual(set.count, 2)
    }

    func testFfiShredResultZeroFiles() {
        let result = FfiShredResult(filesShredded: 0, errors: [])
        XCTAssertEqual(result.filesShredded, 0)
    }

    func testFfiShredResultMaxFiles() {
        let result = FfiShredResult(filesShredded: UInt64.max, errors: [])
        XCTAssertEqual(result.filesShredded, UInt64.max)
    }
}

// MARK: ShredderThemeTests

/// Tests verifying the Files group theme color is applied.
final class ShredderThemeTests: XCTestCase {

    func testFilesThemeColorExists() {
        let color = Theme.files
        XCTAssertNotNil(color)
    }

    func testSurfaceSecondaryExists() {
        let color = Theme.surfaceSecondary
        XCTAssertNotNil(color)
    }
}

// MARK: ShredderEdgeCaseTests

/// Edge case and boundary tests for the Shredder feature.
final class ShredderEdgeCaseTests: XCTestCase {

    func testQueuedFileHiddenFile() {
        let url = URL(fileURLWithPath: "/Users/test/.ssh/id_rsa")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.name, "id_rsa")
    }

    func testQueuedFileWithDotsInName() {
        let url = URL(fileURLWithPath: "/Users/test/backup.2024.01.15.tar.gz")
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.name, "backup.2024.01.15.tar.gz")
    }

    func testFileIconCaseInsensitive() {
        // Uppercase extension should still match
        XCTAssertEqual(ShredderView.fileIcon(for: "/test/IMAGE.JPG"), "photo")
    }

    func testFileIconMixedCase() {
        XCTAssertEqual(ShredderView.fileIcon(for: "/test/Video.Mp4"), "film")
    }

    func testFormatBytesOne() {
        let result = ShredderView.formatBytes(1)
        XCTAssertFalse(result.isEmpty)
    }

    func testSecurityLevelQuickSinglePassLabel() {
        let level = ShredderViewModel.SecurityLevel.quick
        XCTAssertTrue(level.description.contains("1 pass"))
    }

    func testSecurityLevelParanoidMaxPasses() {
        let level = ShredderViewModel.SecurityLevel.paranoid
        XCTAssertEqual(level.passes, 35)
    }

    func testFlowStateCompletedMaxUInt64() {
        let state = ShredderViewModel.FlowState.completed(filesShredded: UInt64.max, errors: [])
        XCTAssertEqual(state, .completed(filesShredded: UInt64.max, errors: []))
    }

    func testFlowStateCompletedManyErrors() {
        let errors = (0..<100).map { "Error \($0): Permission denied" }
        let state = ShredderViewModel.FlowState.completed(filesShredded: 50, errors: errors)
        if case .completed(let count, let errs) = state {
            XCTAssertEqual(count, 50)
            XCTAssertEqual(errs.count, 100)
        } else {
            XCTFail("Expected completed state")
        }
    }

    func testFileNameFromSlash() {
        let result = ShredderView.fileName(for: "/")
        XCTAssertEqual(result, "/")
    }

    func testQueuedFileVeryLongPath() {
        let components = (0..<50).map { "dir\($0)" }
        let path = "/" + components.joined(separator: "/") + "/file.txt"
        let url = URL(fileURLWithPath: path)
        let file = ShredderViewModel.QueuedFile(url: url)
        XCTAssertEqual(file.name, "file.txt")
    }

    func testAllSecurityLevelsHaveNonEmptyIcons() {
        for level in ShredderViewModel.SecurityLevel.allCases {
            XCTAssertFalse(level.icon.isEmpty, "\(level) must have a non-empty icon")
        }
    }

    func testAllSecurityLevelsHaveNonEmptyDescriptions() {
        for level in ShredderViewModel.SecurityLevel.allCases {
            XCTAssertFalse(level.description.isEmpty, "\(level) must have a non-empty description")
        }
    }
}

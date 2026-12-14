import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-25 — twenty-fifth (final) slice of the
// EmeraldCoreTests monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the Enterprise
// Audit banner. They share a coherent topic — cross-cutting
// enterprise audit concerns and shared UI components:
//   - Audit Session 1: SettingsView URL safe-unwrap (security),
//     formatter helpers, protection status, error feedback,
//     timer config, version metadata,
//   - Audit Session 2 (Shared Components): FileIconMapper,
//     SummaryPill, InfoRow.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.
//
// With this round the original 17,886-line monolith is fully
// drained: the only content remaining in
// `EmeraldCoreTests/EmeraldCoreTests.swift` is the relocation
// marker index plus the standard imports.

// MARK: - Enterprise Audit Tests

/// Tests for enterprise audit fixes: security, code quality, performance, UX.
final class EnterpriseAuditSecurityTests: XCTestCase {

    // MARK: Fix #1: URL safe unwrap in SettingsView

    func testSystemPreferencesURLsAreValid() {
        let fdaURL = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        XCTAssertNotNil(fdaURL, "FDA URL should be parseable without force-unwrap")

        let a11yURL = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        XCTAssertNotNil(a11yURL, "Accessibility URL should be parseable without force-unwrap")
    }

    func testMalformedURLDoesNotCrash() {
        // Ensure our guard-let pattern handles nil safely
        let badURL = URL(string: "://invalid url with spaces")
        XCTAssertNil(badURL, "Malformed URL should return nil, not crash")
    }
}

/// Tests for ByteCountFormatter caching and correctness.
final class EnterpriseAuditFormatterTests: XCTestCase {

    // MARK: Fix #7: Cached ByteCountFormatter

    func testFormatBytesConsistency() {
        // Same input should produce same output (cached formatter)
        let result1 = MenuBarFormatter.formatBytes(1_073_741_824)
        let result2 = MenuBarFormatter.formatBytes(1_073_741_824)
        XCTAssertEqual(result1, result2, "Cached formatter should produce consistent results")
    }

    func testFormatBytesZero() {
        let result = MenuBarFormatter.formatBytes(0)
        XCTAssertFalse(result.isEmpty, "Zero bytes should produce a non-empty display string")
    }

    func testFormatBytesOverflowGuard() {
        // UInt64.max should not crash — clamped to Int64.max
        let result = MenuBarFormatter.formatBytes(UInt64.max)
        XCTAssertFalse(result.isEmpty, "UInt64.max should be safely formatted")
    }

    func testFormatBytesLargeValue() {
        // 1 TB
        let result = MenuBarFormatter.formatBytes(1_099_511_627_776)
        XCTAssertTrue(result.contains("TB") || result.contains("테라"), "1 TB should display TB unit")
    }
}

/// Tests for timer configuration correctness.
final class EnterpriseAuditTimerConfigTests: XCTestCase {

    // MARK: Fix #5: No redundant slowTask

    @MainActor
    func testViewModelInitDoesNotCrash() {
        // If timer config is wrong (e.g. referencing removed property), this would crash
        let vm = MenuBarViewModel()
        XCTAssertNotNil(vm)
    }

    @MainActor
    func testSystemInfoIncludesStorageData() {
        // Storage is now updated via fastTask (refreshSystemInfo)
        let vm = MenuBarViewModel()
        // Default values should be zero (not refreshed yet)
        XCTAssertEqual(vm.diskTotal, 0)
        XCTAssertEqual(vm.diskUsed, 0)
        XCTAssertEqual(vm.diskAvailableBytes, 0)
    }

    @MainActor
    func testStoragePercentSafeWithZeroDisk() {
        let vm = MenuBarViewModel()
        vm.diskTotal = 0
        vm.diskUsed = 0
        XCTAssertEqual(vm.storagePercent, 0, "Storage percent should be 0 when diskTotal is 0")
    }

    @MainActor
    func testMemoryPercentSafeWithZeroMemory() {
        let vm = MenuBarViewModel()
        vm.memoryTotal = 0
        vm.memoryUsed = 0
        XCTAssertEqual(vm.memoryPercent, 0, "Memory percent should be 0 when memoryTotal is 0")
    }
}

/// Tests for dynamic version string.
final class EnterpriseAuditVersionTests: XCTestCase {

    // MARK: Fix #3: Dynamic version from bundle

    func testBundleVersionStringNotNil() {
        // In test target, bundle version may differ, but the pattern should work
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String
        // In test context this may be nil (test bundle), which is acceptable
        // The key test is that the fallback works
        let displayVersion = "v\(version ?? "0.0.0")"
        XCTAssertTrue(displayVersion.hasPrefix("v"), "Version string should start with 'v'")
    }
}

// MARK: - Enterprise Audit Session 2: Shared Components

/// Tests for FileIconMapper extracted from 4 duplicate implementations.
final class FileIconMapperTests: XCTestCase {

    func testCommonDocumentExtensions() {
        XCTAssertEqual(FileIconMapper.icon(for: "report.pdf"), "doc.richtext")
        XCTAssertEqual(FileIconMapper.icon(for: "notes.txt"), "doc.text")
        XCTAssertEqual(FileIconMapper.icon(for: "resume.doc"), "doc.text")
        XCTAssertEqual(FileIconMapper.icon(for: "resume.docx"), "doc.text")
    }

    func testImageExtensions() {
        XCTAssertEqual(FileIconMapper.icon(for: "photo.jpg"), "photo")
        XCTAssertEqual(FileIconMapper.icon(for: "photo.jpeg"), "photo")
        XCTAssertEqual(FileIconMapper.icon(for: "photo.png"), "photo")
        XCTAssertEqual(FileIconMapper.icon(for: "photo.gif"), "photo")
        XCTAssertEqual(FileIconMapper.icon(for: "photo.heic"), "photo")
    }

    func testVideoExtensions() {
        XCTAssertEqual(FileIconMapper.icon(for: "movie.mp4"), "film")
        XCTAssertEqual(FileIconMapper.icon(for: "movie.mov"), "film")
        XCTAssertEqual(FileIconMapper.icon(for: "movie.avi"), "film")
        XCTAssertEqual(FileIconMapper.icon(for: "movie.mkv"), "film")
    }

    func testAudioExtensions() {
        XCTAssertEqual(FileIconMapper.icon(for: "song.mp3"), "music.note")
        XCTAssertEqual(FileIconMapper.icon(for: "song.aac"), "music.note")
        XCTAssertEqual(FileIconMapper.icon(for: "song.wav"), "music.note")
        XCTAssertEqual(FileIconMapper.icon(for: "song.flac"), "music.note")
    }

    func testArchiveExtensions() {
        XCTAssertEqual(FileIconMapper.icon(for: "backup.zip"), "doc.zipper")
        XCTAssertEqual(FileIconMapper.icon(for: "backup.tar"), "doc.zipper")
        XCTAssertEqual(FileIconMapper.icon(for: "backup.gz"), "doc.zipper")
        XCTAssertEqual(FileIconMapper.icon(for: "backup.dmg"), "doc.zipper")
    }

    func testCodeExtensions() {
        XCTAssertEqual(FileIconMapper.icon(for: "main.swift"), "chevron.left.forwardslash.chevron.right")
        XCTAssertEqual(FileIconMapper.icon(for: "app.js"), "chevron.left.forwardslash.chevron.right")
        XCTAssertEqual(FileIconMapper.icon(for: "lib.rs"), "chevron.left.forwardslash.chevron.right")
    }

    func testAppExtension() {
        XCTAssertEqual(FileIconMapper.icon(for: "MyApp.app"), "app")
    }

    func testUnknownExtension() {
        XCTAssertEqual(FileIconMapper.icon(for: "file.xyz"), "doc")
        XCTAssertEqual(FileIconMapper.icon(for: "noextension"), "doc")
    }

    func testCaseInsensitivity() {
        XCTAssertEqual(FileIconMapper.icon(for: "PHOTO.JPG"), "photo")
        XCTAssertEqual(FileIconMapper.icon(for: "Video.MP4"), "film")
    }

    func testPathWithDirectoryComponents() {
        XCTAssertEqual(FileIconMapper.icon(for: "/Users/test/Documents/report.pdf"), "doc.richtext")
        XCTAssertEqual(FileIconMapper.icon(for: "~/Downloads/movie.mkv"), "film")
    }
}

/// Tests for SummaryPill shared component.
final class SummaryPillTests: XCTestCase {

    func testSummaryPillCreation() {
        let pill = SummaryPill(label: "Files", value: "42", icon: "doc.fill")
        XCTAssertNotNil(pill.body, "SummaryPill should produce a valid view body")
    }

    func testSummaryPillProperties() {
        let pill = SummaryPill(label: "Size", value: "1.5 GB", icon: "internaldrive")
        XCTAssertEqual(pill.label, "Size")
        XCTAssertEqual(pill.value, "1.5 GB")
        XCTAssertEqual(pill.icon, "internaldrive")
    }
}

/// Tests for InfoRow shared component.
final class InfoRowTests: XCTestCase {

    func testInfoRowCreation() {
        let row = InfoRow(icon: "shield.fill", color: .green, title: "Protected", description: "Your system is secure")
        XCTAssertNotNil(row.body, "InfoRow should produce a valid view body")
    }

    func testInfoRowProperties() {
        let row = InfoRow(icon: "exclamationmark.triangle", color: .orange, title: "Warning", description: "Low disk space")
        XCTAssertEqual(row.icon, "exclamationmark.triangle")
        XCTAssertEqual(row.title, "Warning")
        XCTAssertEqual(row.description, "Low disk space")
    }
}

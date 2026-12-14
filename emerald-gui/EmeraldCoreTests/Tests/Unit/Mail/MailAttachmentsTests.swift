import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-4 — fourth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift`. They share a coherent
// topic — Mail Attachments: FfiMailAttachment data + FfiMailScanResult
// fixture + sorting + selection + per-extension icon mapping +
// filename extraction + cleanup options + ContentView routing.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this files imports and the section header above.

// ═══════════════════════════════════════════════════════════
// MARK: - Mail Attachments Tests (B3-05)
// ═══════════════════════════════════════════════════════════

// MARK: - FfiMailAttachment Data Tests

final class MailAttachmentDataTests: XCTestCase {

    func testMailAttachmentProperties() {
        let attachment = FfiMailAttachment(
            path: "/Users/test/Library/Mail/V10/uuid/INBOX.mbox/Attachments/report.pdf",
            size: 15_728_640,
            subject: "Q4 Financial Report",
            date: "2025-12-15 14:30"
        )
        XCTAssertEqual(attachment.path, "/Users/test/Library/Mail/V10/uuid/INBOX.mbox/Attachments/report.pdf")
        XCTAssertEqual(attachment.size, 15_728_640)
        XCTAssertEqual(attachment.subject, "Q4 Financial Report")
        XCTAssertEqual(attachment.date, "2025-12-15 14:30")
    }

    func testMailAttachmentWithNilSubject() {
        let attachment = FfiMailAttachment(
            path: "/Users/test/Library/Mail Downloads/image.png",
            size: 2_048_000,
            subject: nil,
            date: "2026-01-20 09:15"
        )
        XCTAssertNil(attachment.subject)
        XCTAssertNotNil(attachment.date)
    }

    func testMailAttachmentWithNilDate() {
        let attachment = FfiMailAttachment(
            path: "/Users/test/Library/Mail Downloads/doc.docx",
            size: 524_288,
            subject: "Meeting Notes",
            date: nil
        )
        XCTAssertNotNil(attachment.subject)
        XCTAssertNil(attachment.date)
    }

    func testMailAttachmentWithBothNilMetadata() {
        let attachment = FfiMailAttachment(
            path: "/Users/test/Library/Mail Downloads/unknown.bin",
            size: 1024,
            subject: nil,
            date: nil
        )
        XCTAssertNil(attachment.subject)
        XCTAssertNil(attachment.date)
    }

    func testMailAttachmentZeroSize() {
        let attachment = FfiMailAttachment(
            path: "/empty/file",
            size: 0,
            subject: nil,
            date: nil
        )
        XCTAssertEqual(attachment.size, 0)
    }

    func testMailAttachmentLargeSize() {
        // 2 GB attachment
        let attachment = FfiMailAttachment(
            path: "/large/video.mov",
            size: 2_147_483_648,
            subject: "Video Presentation",
            date: "2026-03-01 10:00"
        )
        XCTAssertEqual(attachment.size, 2_147_483_648)
    }
}

// MARK: - FfiMailScanResult Tests

final class MailScanResultTests: XCTestCase {

    func testScanResultWithAttachments() {
        let result = FfiMailScanResult(
            attachments: [
                FfiMailAttachment(path: "/a.pdf", size: 1024, subject: "Test", date: "2026-01-01 00:00"),
                FfiMailAttachment(path: "/b.jpg", size: 2048, subject: nil, date: nil),
            ],
            totalSize: 3072
        )
        XCTAssertEqual(result.attachments.count, 2)
        XCTAssertEqual(result.totalSize, 3072)
    }

    func testScanResultEmpty() {
        let result = FfiMailScanResult(
            attachments: [],
            totalSize: 0
        )
        XCTAssertTrue(result.attachments.isEmpty)
        XCTAssertEqual(result.totalSize, 0)
    }

    func testScanResultTotalSizeConsistency() {
        let attachments = [
            FfiMailAttachment(path: "/a", size: 100, subject: nil, date: nil),
            FfiMailAttachment(path: "/b", size: 200, subject: nil, date: nil),
            FfiMailAttachment(path: "/c", size: 300, subject: nil, date: nil),
        ]
        let totalSize = attachments.reduce(0 as UInt64) { $0 + $1.size }
        let result = FfiMailScanResult(
            attachments: attachments,
            totalSize: totalSize
        )
        XCTAssertEqual(result.totalSize, 600)
    }

    func testScanResultManyAttachments() {
        // Verify handling of large result sets
        let attachments = (0..<1000).map { i in
            FfiMailAttachment(
                path: "/attachment_\(i).pdf",
                size: UInt64(i * 1024),
                subject: "Email \(i)",
                date: nil
            )
        }
        let totalSize = attachments.reduce(0 as UInt64) { $0 + $1.size }
        let result = FfiMailScanResult(attachments: attachments, totalSize: totalSize)
        XCTAssertEqual(result.attachments.count, 1000)
    }
}

// MARK: - Mail Attachment Sorting Tests

final class MailAttachmentSortingTests: XCTestCase {

    func testSortByDescendingSize() {
        let attachments = [
            FfiMailAttachment(path: "/small", size: 100, subject: nil, date: nil),
            FfiMailAttachment(path: "/large", size: 10000, subject: nil, date: nil),
            FfiMailAttachment(path: "/medium", size: 5000, subject: nil, date: nil),
        ]
        let sorted = attachments.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted[0].path, "/large")
        XCTAssertEqual(sorted[1].path, "/medium")
        XCTAssertEqual(sorted[2].path, "/small")
    }

    func testSortEqualSizesStable() {
        let attachments = [
            FfiMailAttachment(path: "/a", size: 1000, subject: nil, date: nil),
            FfiMailAttachment(path: "/b", size: 1000, subject: nil, date: nil),
            FfiMailAttachment(path: "/c", size: 1000, subject: nil, date: nil),
        ]
        let sorted = attachments.sorted { $0.size > $1.size }
        // All same size — at least all should be present
        XCTAssertEqual(sorted.count, 3)
        XCTAssertEqual(Set(sorted.map(\.path)), Set(["/a", "/b", "/c"]))
    }

    func testSortSingleElement() {
        let attachments = [
            FfiMailAttachment(path: "/only", size: 500, subject: nil, date: nil),
        ]
        let sorted = attachments.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 1)
        XCTAssertEqual(sorted[0].path, "/only")
    }

    func testSortEmpty() {
        let attachments: [FfiMailAttachment] = []
        let sorted = attachments.sorted { $0.size > $1.size }
        XCTAssertTrue(sorted.isEmpty)
    }
}

// MARK: - Mail Attachment Selection Tests

final class MailAttachmentSelectionTests: XCTestCase {

    private func makeAttachments(_ count: Int) -> [FfiMailAttachment] {
        (0..<count).map { i in
            FfiMailAttachment(
                path: "/attachment_\(i).pdf",
                size: UInt64((i + 1) * 1024),
                subject: nil,
                date: nil
            )
        }
    }

    func testSelectAll() {
        let attachments = makeAttachments(5)
        let allPaths = Set(attachments.map(\.path))
        var selected = Set<String>()
        selected.formUnion(allPaths)
        XCTAssertEqual(selected.count, 5)
        XCTAssertTrue(allPaths.isSubset(of: selected))
    }

    func testDeselectAll() {
        let attachments = makeAttachments(5)
        let allPaths = Set(attachments.map(\.path))
        var selected = allPaths
        selected.subtract(allPaths)
        XCTAssertTrue(selected.isEmpty)
    }

    func testPartialSelection() {
        let attachments = makeAttachments(5)
        let allPaths = Set(attachments.map(\.path))
        let selected: Set<String> = ["/attachment_0.pdf", "/attachment_2.pdf"]

        let allSelected = allPaths.isSubset(of: selected)
        let someSelected = !allSelected && !allPaths.isDisjoint(with: selected)

        XCTAssertFalse(allSelected)
        XCTAssertTrue(someSelected)
    }

    func testSelectedSizeComputation() {
        let attachments = [
            FfiMailAttachment(path: "/a", size: 100, subject: nil, date: nil),
            FfiMailAttachment(path: "/b", size: 200, subject: nil, date: nil),
            FfiMailAttachment(path: "/c", size: 300, subject: nil, date: nil),
        ]
        let selected: Set<String> = ["/a", "/c"]
        let totalSelected = attachments
            .filter { selected.contains($0.path) }
            .reduce(0 as UInt64) { $0 + $1.size }
        XCTAssertEqual(totalSelected, 400)
    }

    func testEmptySelectionSize() {
        let attachments = makeAttachments(3)
        let selected = Set<String>()
        let totalSelected = attachments
            .filter { selected.contains($0.path) }
            .reduce(0 as UInt64) { $0 + $1.size }
        XCTAssertEqual(totalSelected, 0)
    }

    func testExtractPathsFromMailScanResult() {
        let result = FfiMailScanResult(
            attachments: [
                FfiMailAttachment(path: "/doc.pdf", size: 1000, subject: "Report", date: nil),
                FfiMailAttachment(path: "/img.jpg", size: 2000, subject: nil, date: nil),
            ],
            totalSize: 3000
        )
        let paths = result.attachments.map(\.path)
        XCTAssertEqual(paths, ["/doc.pdf", "/img.jpg"])
    }

    func testToggleSelection() {
        var selected: Set<String> = ["/a"]
        // Toggle /a off
        selected.remove("/a")
        XCTAssertFalse(selected.contains("/a"))
        // Toggle /a on
        selected.insert("/a")
        XCTAssertTrue(selected.contains("/a"))
    }
}

// MARK: - Mail Attachment Icon Mapping Tests

final class MailAttachmentIconMappingTests: XCTestCase {

    /// Mirrors the icon mapping logic used in MailAttachmentsResultsContent
    private func iconForExtension(_ filename: String) -> String {
        let ext = (filename as NSString).pathExtension.lowercased()
        switch ext {
        case "pdf":
            return "doc.richtext.fill"
        case "jpg", "jpeg", "png", "gif", "heic", "tiff", "webp", "bmp":
            return "photo.fill"
        case "doc", "docx", "pages", "rtf", "txt":
            return "doc.text.fill"
        case "xls", "xlsx", "numbers", "csv":
            return "tablecells.fill"
        case "ppt", "pptx", "key":
            return "slider.horizontal.below.rectangle"
        case "zip", "gz", "tar", "rar", "7z", "dmg":
            return "archivebox.fill"
        case "mp3", "wav", "aac", "m4a", "flac":
            return "music.note"
        case "mp4", "mov", "avi", "mkv", "m4v":
            return "film.fill"
        case "html", "htm":
            return "globe"
        case "eml":
            return "envelope.fill"
        default:
            return "paperclip"
        }
    }

    func testPdfIcon() {
        XCTAssertEqual(iconForExtension("report.pdf"), "doc.richtext.fill")
    }

    func testJpegIcons() {
        XCTAssertEqual(iconForExtension("photo.jpg"), "photo.fill")
        XCTAssertEqual(iconForExtension("photo.jpeg"), "photo.fill")
    }

    func testPngIcon() {
        XCTAssertEqual(iconForExtension("screenshot.png"), "photo.fill")
    }

    func testHeicIcon() {
        XCTAssertEqual(iconForExtension("photo.heic"), "photo.fill")
    }

    func testDocxIcon() {
        XCTAssertEqual(iconForExtension("letter.docx"), "doc.text.fill")
    }

    func testTxtIcon() {
        XCTAssertEqual(iconForExtension("notes.txt"), "doc.text.fill")
    }

    func testXlsxIcon() {
        XCTAssertEqual(iconForExtension("data.xlsx"), "tablecells.fill")
    }

    func testCsvIcon() {
        XCTAssertEqual(iconForExtension("export.csv"), "tablecells.fill")
    }

    func testPptxIcon() {
        XCTAssertEqual(iconForExtension("slides.pptx"), "slider.horizontal.below.rectangle")
    }

    func testKeyIcon() {
        XCTAssertEqual(iconForExtension("presentation.key"), "slider.horizontal.below.rectangle")
    }

    func testZipIcon() {
        XCTAssertEqual(iconForExtension("archive.zip"), "archivebox.fill")
    }

    func testDmgIcon() {
        XCTAssertEqual(iconForExtension("installer.dmg"), "archivebox.fill")
    }

    func testMp3Icon() {
        XCTAssertEqual(iconForExtension("song.mp3"), "music.note")
    }

    func testMp4Icon() {
        XCTAssertEqual(iconForExtension("video.mp4"), "film.fill")
    }

    func testMovIcon() {
        XCTAssertEqual(iconForExtension("recording.mov"), "film.fill")
    }

    func testHtmlIcon() {
        XCTAssertEqual(iconForExtension("page.html"), "globe")
    }

    func testEmlIcon() {
        XCTAssertEqual(iconForExtension("message.eml"), "envelope.fill")
    }

    func testUnknownExtensionFallback() {
        XCTAssertEqual(iconForExtension("data.xyz"), "paperclip")
    }

    func testNoExtensionFallback() {
        XCTAssertEqual(iconForExtension("README"), "paperclip")
    }

    func testAllImageExtensions() {
        let imageExts = ["jpg", "jpeg", "png", "gif", "heic", "tiff", "webp", "bmp"]
        for ext in imageExts {
            XCTAssertEqual(iconForExtension("file.\(ext)"), "photo.fill",
                           "\(ext) should map to photo.fill")
        }
    }

    func testAllArchiveExtensions() {
        let archiveExts = ["zip", "gz", "tar", "rar", "7z", "dmg"]
        for ext in archiveExts {
            XCTAssertEqual(iconForExtension("file.\(ext)"), "archivebox.fill",
                           "\(ext) should map to archivebox.fill")
        }
    }

    func testAllAudioExtensions() {
        let audioExts = ["mp3", "wav", "aac", "m4a", "flac"]
        for ext in audioExts {
            XCTAssertEqual(iconForExtension("file.\(ext)"), "music.note",
                           "\(ext) should map to music.note")
        }
    }

    func testAllVideoExtensions() {
        let videoExts = ["mp4", "mov", "avi", "mkv", "m4v"]
        for ext in videoExts {
            XCTAssertEqual(iconForExtension("file.\(ext)"), "film.fill",
                           "\(ext) should map to film.fill")
        }
    }
}

// MARK: - Mail Attachment Filename Extraction Tests

final class MailAttachmentFilenameTests: XCTestCase {

    private func extractFilename(_ path: String) -> String {
        (path as NSString).lastPathComponent
    }

    func testSimpleFilename() {
        XCTAssertEqual(
            extractFilename("/Users/test/Library/Mail Downloads/report.pdf"),
            "report.pdf"
        )
    }

    func testNestedMailPath() {
        XCTAssertEqual(
            extractFilename("/Users/test/Library/Mail/V10/uuid/INBOX.mbox/12345/Attachments/photo.jpg"),
            "photo.jpg"
        )
    }

    func testFilenameWithSpaces() {
        XCTAssertEqual(
            extractFilename("/path/to/My Document File.docx"),
            "My Document File.docx"
        )
    }

    func testFilenameWithSpecialCharacters() {
        XCTAssertEqual(
            extractFilename("/path/to/file (2).pdf"),
            "file (2).pdf"
        )
    }

    func testRootLevelFile() {
        XCTAssertEqual(extractFilename("/file.txt"), "file.txt")
    }
}

// MARK: - Mail Attachment Cleanup Options Tests

final class MailAttachmentCleanupOptionsTests: XCTestCase {

    func testDefaultMailCleanupUsesTrash() {
        // Mail cleanup should default to trash for safety
        let options = FfiCleanupOptions(
            useTrash: true,
            secureDelete: false,
            force: false,
            dryRun: false
        )
        XCTAssertTrue(options.useTrash, "Mail cleanup should default to trash")
        XCTAssertFalse(options.force, "Mail cleanup should not force delete")
        XCTAssertFalse(options.secureDelete, "Mail cleanup should not secure delete by default")
        XCTAssertFalse(options.dryRun, "Mail cleanup should not be dry run by default")
    }

    func testCleanSummaryFromCleanupResult() {
        // Simulate the conversion from FfiCleanupResult to CleanSummary
        let ffiResult = FfiCleanupResult(
            filesDeleted: 42,
            bytesFreed: 157_286_400,
            errors: [],
            durationSecs: 1.5
        )
        let summary = CleanSummary(
            filesDeleted: ffiResult.filesDeleted,
            bytesFreed: ffiResult.bytesFreed,
            durationSecs: ffiResult.durationSecs,
            errors: ffiResult.errors
        )
        XCTAssertEqual(summary.filesDeleted, 42)
        XCTAssertEqual(summary.bytesFreed, 157_286_400)
        XCTAssertEqual(summary.durationSecs, 1.5, accuracy: 0.001)
        XCTAssertTrue(summary.isSuccess)
    }

    func testCleanSummaryWithErrors() {
        let summary = CleanSummary(
            filesDeleted: 10,
            bytesFreed: 50_000,
            durationSecs: 0.8,
            errors: ["Permission denied: /protected/file"]
        )
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(summary.errors.count, 1)
    }
}

// MARK: - Mail Attachments ContentView Routing Tests

final class MailAttachmentsRoutingTests: XCTestCase {

    func testMailAttachmentsSidebarSection() {
        XCTAssertEqual(SidebarSection.mailAttachments.rawValue, "Mail Attachments")
        XCTAssertEqual(SidebarSection.mailAttachments.icon, "envelope.badge.fill")
        XCTAssertEqual(SidebarSection.mailAttachments.group, .cleanup)
    }

    func testMailAttachmentsIsInCleanupGroup() {
        let cleanupItems = SidebarGroup.cleanup.items
        XCTAssertTrue(cleanupItems.contains(.mailAttachments))
    }

    func testMailAttachmentsNavigationSectionId() {
        let section = SidebarSection.mailAttachments
        XCTAssertEqual(section.id, "Mail Attachments")
        XCTAssertFalse(section.icon.isEmpty)
    }

    func testCleanupGroupContainsMail() {
        // Mail Attachments should appear between System Junk and Trash Bins
        let cleanupItems = SidebarGroup.cleanup.items
        XCTAssertTrue(cleanupItems.contains(.systemJunk))
        XCTAssertTrue(cleanupItems.contains(.mailAttachments))
        XCTAssertTrue(cleanupItems.contains(.trashBins))
    }

    func testCleanupGroupOrder() {
        let cleanupItems = SidebarGroup.cleanup.items
        guard let junkIdx = cleanupItems.firstIndex(of: .systemJunk),
              let mailIdx = cleanupItems.firstIndex(of: .mailAttachments),
              let trashIdx = cleanupItems.firstIndex(of: .trashBins) else {
            XCTFail("All cleanup items should be present")
            return
        }
        // Order should be: System Junk < Mail Attachments < Trash Bins
        XCTAssertLessThan(junkIdx, mailIdx)
        XCTAssertLessThan(mailIdx, trashIdx)
    }
}


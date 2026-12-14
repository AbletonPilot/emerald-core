import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-7 — seventh slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift`. They share a coherent
// topic — the cleanup-result rendering pipeline:
//   - UInt64.formattedBytes byte-formatting extension (used by
//     stat cards and accessibility summaries),
//   - FileRowItem identity + safety flag (per-file row model),
//   - CategoryBadge FFI-string-to-bucket mapping (cleanup vs
//     protection vs files vs applications colour coding),
//   - CleanSummary success/error semantics (FFI cleanup result),
//   - CleanupResultView default/custom property surface, duration
//     formatting, reclaimed-percentage math, error-section grammar,
//     accessibility summary, stat-card values, and view construction,
//   - CleanupResultView integration with ScanCleanFlowView and
//     TrashBinsView (the two consumers in production).
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - Size Formatting Tests

final class SizeFormattingTests: XCTestCase {

    func testBytesFormattingZero() {
        XCTAssertEqual(UInt64(0).formattedBytes, "0 bytes")
    }

    func testBytesFormattingBytes() {
        XCTAssertEqual(UInt64(512).formattedBytes, "512 bytes")
    }

    func testBytesFormattingKilobytes() {
        XCTAssertEqual(UInt64(1024).formattedBytes, "1 KB")
    }

    func testBytesFormattingMegabytes() {
        XCTAssertEqual(UInt64(1_048_576).formattedBytes, "1 MB")
    }

    func testBytesFormattingGigabytes() {
        XCTAssertEqual(UInt64(1_073_741_824).formattedBytes, "1.07 GB")
    }

    func testBytesFormattingTerabytes() {
        XCTAssertEqual(UInt64(1_099_511_627_776).formattedBytes, "1.1 TB")
    }

    func testBytesFormattingFractional() {
        // 1.5 GiB in Finder units
        XCTAssertEqual(UInt64(1_610_612_736).formattedBytes, "1.61 GB")
    }

    func testBytesFormattingLargeValue() {
        // 100 GiB in Finder units
        XCTAssertEqual(UInt64(107_374_182_400).formattedBytes, "107.37 GB")
    }

    func testBytesFormattingEdgeCase1023Bytes() {
        // Finder's decimal units: 1 KB = 1,000 bytes.
        XCTAssertEqual(UInt64(1023).formattedBytes, "1 KB")
    }

    func testBytesFormattingDecimalBoundaryMatchesFinder() {
        XCTAssertEqual(UInt64(1).formattedBytes, "1 byte")
        XCTAssertEqual(UInt64(999).formattedBytes, "999 bytes")
        XCTAssertEqual(UInt64(1000).formattedBytes, "1 KB")
        // A 128 MiB fixture reads as Finder shows it.
        XCTAssertEqual(UInt64(134_217_728).formattedBytes, "134.2 MB")
    }

    func testMemoryFormattingUsesActivityMonitorUnits() {
        XCTAssertEqual(UInt64(19_327_352_832).formattedMemoryBytes, "18 GB")
        XCTAssertEqual(UInt64(134_217_728).formattedMemoryBytes, "128 MB")
        XCTAssertEqual(UInt64(0).formattedMemoryBytes, "0 bytes")
    }

    func testByteFormattingFollowsFoundationPolicyInAnyLocale() {
        func reference(_ style: ByteCountFormatter.CountStyle) -> ByteCountFormatter {
            let formatter = ByteCountFormatter()
            formatter.countStyle = style
            formatter.allowsNonnumericFormatting = false
            return formatter
        }
        let file = reference(.file)
        let memory = reference(.memory)
        for bytes: UInt64 in [0, 1, 999, 1000, 1024, 134_217_728, 1_073_741_824, 994_662_584_320] {
            XCTAssertEqual(bytes.formattedBytes, file.string(fromByteCount: Int64(bytes)))
            XCTAssertEqual(bytes.formattedMemoryBytes, memory.string(fromByteCount: Int64(bytes)))
        }
    }

    func testByteFormattingPartsAndOverflowAreDisplayOnly() {
        let parts = UInt64(134_217_728).formattedByteParts
        XCTAssertEqual(parts.count, "134.2")
        XCTAssertEqual(parts.unit, "MB")
        // Values beyond Int64 clamp for display instead of trapping.
        XCTAssertFalse(UInt64.max.formattedBytes.isEmpty)
    }
}

// MARK: - FileRowItem Tests

final class FileRowItemTests: XCTestCase {

    func testDisplayNameExtraction() {
        let item = FileRowItem(path: "/Users/dev/Library/Caches/com.apple.Safari", size: 1024, category: "System Cache")
        XCTAssertEqual(item.displayName, "com.apple.Safari")
    }

    func testDisplayNameRootPath() {
        let item = FileRowItem(path: "/tmp", size: 0, category: "Temp")
        XCTAssertEqual(item.displayName, "tmp")
    }

    func testIdMatchesPath() {
        let path = "/Users/dev/test.txt"
        let item = FileRowItem(path: path, size: 100, category: "File")
        XCTAssertEqual(item.id, path)
    }

    func testDefaultSafeToDelete() {
        let item = FileRowItem(path: "/tmp/test", size: 100, category: "Temp")
        XCTAssertTrue(item.isSafeToDelete)
    }

    func testUnsafeToDelete() {
        let item = FileRowItem(path: "/tmp/test", size: 100, category: "Temp", isSafeToDelete: false)
        XCTAssertFalse(item.isSafeToDelete)
    }

    func testHashableConformance() {
        let item1 = FileRowItem(path: "/a", size: 100, category: "Cache")
        let item2 = FileRowItem(path: "/b", size: 200, category: "Log")
        let set: Set<FileRowItem> = [item1, item2]
        XCTAssertEqual(set.count, 2)
    }

    func testIdenticalPathsHash() {
        let item1 = FileRowItem(path: "/same", size: 100, category: "Cache")
        let item2 = FileRowItem(path: "/same", size: 200, category: "Log")
        let set: Set<FileRowItem> = [item1, item2]
        // Same path = same id = same hash
        XCTAssertEqual(set.count, 1)
    }
}

// MARK: - CategoryBadge Tests

final class CategoryBadgeTests: XCTestCase {

    func testFromFFICategoryCache() {
        let badge = CategoryBadge.fromFFICategory("System Cache")
        XCTAssertEqual(badge.label, "System Cache")
        XCTAssertEqual(badge.category, .cleanup)
    }

    func testFromFFICategoryMalware() {
        let badge = CategoryBadge.fromFFICategory("Malware Detected")
        XCTAssertEqual(badge.category, .protection)
    }

    func testFromFFICategoryLog() {
        let badge = CategoryBadge.fromFFICategory("User Log")
        XCTAssertEqual(badge.category, .cleanup)
    }

    func testFromFFICategoryApp() {
        let badge = CategoryBadge.fromFFICategory("Outdated App")
        XCTAssertEqual(badge.category, .applications)
    }

    func testFromFFICategoryDuplicate() {
        let badge = CategoryBadge.fromFFICategory("Duplicate File")
        XCTAssertEqual(badge.category, .files)
    }

    func testFromFFICategoryUnknown() {
        let badge = CategoryBadge.fromFFICategory("SomeUnknownCategory")
        XCTAssertEqual(badge.category, .info)
    }

    func testCategoryColors() {
        // Each category must have a distinct color
        let categories: [CategoryBadge.Category] = [.cleanup, .protection, .speed, .applications, .files, .info]
        for category in categories {
            XCTAssertNotNil(category.color, "\(category) should have a color")
        }
    }

    // CRITICAL FIX VERIFICATION: mail and trash map to .cleanup
    func testFromFFICategoryMail() {
        let badge = CategoryBadge.fromFFICategory("Mail Attachment")
        XCTAssertEqual(badge.category, .cleanup)
    }

    func testFromFFICategoryTrash() {
        let badge = CategoryBadge.fromFFICategory("Trash Item")
        XCTAssertEqual(badge.category, .cleanup)
    }

    func testFromFFICategoryLargeFile() {
        let badge = CategoryBadge.fromFFICategory("Large File")
        XCTAssertEqual(badge.category, .files)
    }

    func testFromFFICategoryPrivacy() {
        let badge = CategoryBadge.fromFFICategory("Privacy Data")
        XCTAssertEqual(badge.category, .protection)
    }
}

// MARK: - CleanSummary Tests

final class CleanSummaryTests: XCTestCase {

    func testPermanentPreviewSeparatesPlannedFromActualRemoval() {
        let result = FfiCleanupResult(
            filesDeleted: 0,
            plannedFiles: 2,
            isDryRun: true,
            bytesFreed: 1_000,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .permanentDelete,
            errors: [],
            durationSecs: 0.2
        )

        let summary = CleanSummary(result)

        XCTAssertEqual(summary.filesDeleted, 0)
        XCTAssertEqual(summary.plannedFiles, 2)
        XCTAssertTrue(summary.isDryRun)
        XCTAssertEqual(summary.displayedFileCount, 2)
        XCTAssertEqual(summary.filesMetricLabel, "Would Remove")
    }

    func testTrashPreviewAndActualUseDifferentCountSemantics() {
        let preview = CleanSummary(FfiCleanupResult(
            filesDeleted: 0,
            plannedFiles: 3,
            isDryRun: true,
            bytesFreed: 900,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .trash,
            errors: [],
            durationSecs: 0
        ))
        let actual = CleanSummary(FfiCleanupResult(
            filesDeleted: 3,
            plannedFiles: 3,
            isDryRun: false,
            bytesFreed: 900,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 900,
            mode: .trash,
            errors: [],
            durationSecs: 0.2
        ))

        XCTAssertEqual(preview.filesDeleted, 0)
        XCTAssertEqual(preview.displayedFileCount, 3)
        XCTAssertEqual(preview.filesMetricLabel, "Would Remove")
        XCTAssertEqual(actual.filesDeleted, 3)
        XCTAssertEqual(actual.displayedFileCount, 3)
        XCTAssertEqual(actual.filesMetricLabel, "Items Moved to Trash")
    }

    func testTrashCompletionStatusDoesNotClaimSpaceWasFreed() {
        let summary = CleanSummary(
            filesDeleted: 1,
            bytesFreed: 0,
            durationSecs: 0.2,
            errors: [],
            logicalBytesRemoved: 0,
            bytesReadyToReclaim: 1_024,
            mode: .trash
        )

        XCTAssertEqual(
            summary.completionStatusDescription,
            "Moved 1 item to Trash · File size: 1 KB"
        )
    }

    func testPermanentCompletionStatusUsesSingularItemGrammar() {
        let summary = CleanSummary(
            filesDeleted: 1,
            bytesFreed: 1_024,
            durationSecs: 0.2,
            errors: []
        )

        XCTAssertEqual(summary.completionStatusDescription, "Freed 1 KB by removing 1 item")
    }

    func testFFIPermanentResultPreservesTruthfulSpaceMetrics() {
        let result = FfiCleanupResult(
            filesDeleted: 2,
            plannedFiles: 2,
            isDryRun: false,
            bytesFreed: 1_000,
            logicalBytesRemoved: 1_000,
            availableCapacityDelta: 700,
            availableCapacityMeasured: true,
            bytesReadyToReclaim: 0,
            mode: .permanentDelete,
            errors: [],
            durationSecs: 0.2
        )

        let summary = CleanSummary(result)

        XCTAssertEqual(summary.logicalBytesRemoved, 1_000)
        XCTAssertEqual(summary.availableCapacityDelta, 700)
        XCTAssertTrue(summary.availableCapacityMeasured)
        XCTAssertEqual(summary.bytesReadyToReclaim, 0)
        XCTAssertEqual(summary.mode, .permanentDelete)
    }

    func testFFITrashResultPreservesReadyToReclaimWithoutClaimingCapacity() {
        let result = FfiCleanupResult(
            filesDeleted: 2,
            plannedFiles: 2,
            isDryRun: false,
            bytesFreed: 0,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 1_000,
            mode: .trash,
            errors: [],
            durationSecs: 0.2
        )

        let summary = CleanSummary(result)

        XCTAssertEqual(summary.logicalBytesRemoved, 0)
        XCTAssertEqual(summary.availableCapacityDelta, 0)
        XCTAssertFalse(summary.availableCapacityMeasured)
        XCTAssertEqual(summary.bytesReadyToReclaim, 1_000)
        XCTAssertEqual(summary.mode, .trash)
    }

    func testSuccessWhenNoErrors() {
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 1024, durationSecs: 0.5, errors: [])
        XCTAssertTrue(summary.isSuccess)
    }

    func testFailureWhenErrors() {
        let summary = CleanSummary(filesDeleted: 5, bytesFreed: 512, durationSecs: 0.3, errors: ["Permission denied"])
        XCTAssertFalse(summary.isSuccess)
    }

    func testMultipleErrors() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0.1, errors: ["err1", "err2"])
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(summary.errors.count, 2)
    }

    func testPartialWhenFewerItemsMovedThanPlanned() {
        let summary = CleanSummary(
            filesDeleted: 1,
            bytesFreed: 1_024,
            durationSecs: 0.1,
            errors: [],
            plannedFiles: 2,
            logicalBytesRemoved: 0,
            bytesReadyToReclaim: 1_024,
            mode: .trash
        )

        XCTAssertTrue(summary.isPartial)
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(CleanupResultView(summary: summary).displayTitle, "Cleanup Partially Completed")
    }

    func testInsufficientSpacePartialTrashReceiptUsesSpecificGuidanceAndPreservesReceipt() {
        let summary = systemJunkSummary(
            terminal: .partial,
            failedFiles: 1,
            notAttemptedFiles: 1,
            failureReason: .insufficientSpace,
            errors: ["The disk is full"]
        )

        XCTAssertEqual(
            summary.followUpGuidance,
            "Some items could not be moved to Trash because the disk is full. Free up space, then scan again."
        )
        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.bytesReadyToReclaim, 8)
        XCTAssertEqual(summary.controlledOutcome?.failedFiles, 1)
        XCTAssertEqual(summary.controlledOutcome?.notAttemptedFiles, 1)
        XCTAssertEqual(summary.controlledOutcome?.failureReason, .insufficientSpace)
    }

    func testUnknownPartialFailureKeepsExistingGenericGuidance() {
        let summary = systemJunkSummary(
            terminal: .partial,
            failedFiles: 1,
            notAttemptedFiles: 1,
            failureReason: nil,
            errors: ["A selected item could not be moved"]
        )

        XCTAssertEqual(
            summary.followUpGuidance,
            "Already moved files remain in Trash. Scan again to review the remaining items; nothing else is moved automatically."
        )
    }

    @MainActor
    func testMissingTrashReceiptQualifiesConfirmedMetricsAndDoesNotClaimNothingMoved() async {
        await Task.yield()
        for confirmedMoves: UInt64 in [0, 1] {
            let summary = CleanSummary(filesDeleted: confirmedMoves, bytesFreed: 0,
                durationSecs: 0.1, errors: ["Receipt unavailable"], plannedFiles: 3,
                bytesReadyToReclaim: confirmedMoves * 10, mode: .trash,
                controlledOutcome: .init(terminal: .partial, failedFiles: nil, notAttemptedFiles: nil))
            let guidance = "Only confirmed moves are shown. Additional files may have moved; failed and not-attempted counts are unknown. Scan again before making changes."
            XCTAssertEqual(summary.followUpGuidance, guidance)
            XCTAssertEqual(summary.completionStatusDescription, guidance)
            XCTAssertEqual(summary.filesMetricLabel, "Confirmed Moves to Trash")
            let view = CleanupResultView(summary: summary)
            XCTAssertTrue(view.accessibilitySummary.contains("Confirmed Moves to Trash: \(confirmedMoves)"))
            XCTAssertTrue(view.accessibilitySummary.contains("Confirmed Size in Trash:"))
            XCTAssertTrue(view.accessibilitySummary.contains(guidance))
            XCTAssertFalse(view.accessibilitySummary.contains("No files were moved"))
        }
    }

    @MainActor
    func testKnownZeroMoveReceiptStillUsesDefiniteNoMoveGuidance() async {
        await Task.yield()
        let summary = systemJunkSummary(terminal: .partial, failedFiles: 1,
            notAttemptedFiles: 2, failureReason: nil, errors: [], filesDeleted: 0)
        XCTAssertEqual(summary.filesMetricLabel, "Items Moved to Trash")
        XCTAssertEqual(summary.followUpGuidance,
            "No files were moved to Trash. Scan again to review the remaining items; nothing else is moved automatically.")
    }

    @MainActor
    func testConfirmedTrashMetricTranslationsAreBundledForAllShippedLanguages() async throws {
        await Task.yield()
        let expected = [
            "en": ["Confirmed Moves to Trash", "Confirmed Size in Trash"],
            "ko": ["확인된 휴지통 이동", "확인된 휴지통 파일 크기"],
            "ja": ["確認済みのゴミ箱への移動", "確認済みのゴミ箱内のサイズ"],
            "zh-Hans": ["已确认移至废纸篓", "已确认的废纸篓文件大小"],
            "fr": ["Déplacements confirmés vers la Corbeille", "Taille confirmée dans la Corbeille"],
            "de": ["Bestätigte Verschiebungen in den Papierkorb", "Bestätigte Größe im Papierkorb"],
            "es": ["Traslados confirmados a la Papelera", "Tamaño confirmado en la Papelera"],
        ]
        let keys = ["cleanupResult.stat.confirmedTrashMoves", "cleanupResult.stat.confirmedTrashSize"]
        for (locale, labels) in expected {
            let url = try XCTUnwrap(Bundle.main.url(forResource: locale, withExtension: "lproj"))
            let bundle = try XCTUnwrap(Bundle(url: url))
            for (key, label) in zip(keys, labels) {
                XCTAssertEqual(bundle.localizedString(forKey: key, value: "__missing__", table: "Localizable"), label, locale)
            }
        }
    }

    func testRecoveryCancelledAndCompletedReceiptsDoNotUseInsufficientSpaceGuidance() {
        let spaceGuidance = "Some items could not be moved to Trash because the disk is full. Free up space, then scan again."
        let recovery = systemJunkSummary(
            terminal: .recoveryRequired, failedFiles: nil, notAttemptedFiles: nil,
            failureReason: .insufficientSpace, errors: []
        )
        let cancelled = systemJunkSummary(
            terminal: .cancelled, failedFiles: 1, notAttemptedFiles: 1,
            failureReason: .insufficientSpace, errors: []
        )
        let completed = systemJunkSummary(
            terminal: .completed, failedFiles: 0, notAttemptedFiles: 0,
            failureReason: .insufficientSpace, errors: [], filesDeleted: 3
        )

        XCTAssertEqual(
            recovery.followUpGuidance,
            "Only confirmed moves are shown. Additional files may have moved; failed and not-attempted counts are unknown. Scan again before making changes."
        )
        XCTAssertNotEqual(cancelled.followUpGuidance, spaceGuidance)
        XCTAssertNil(completed.followUpGuidance)
    }

    func testDryRunPermanentDeleteAndZeroFailuresSuppressInsufficientSpaceGuidance() {
        let dryRun = systemJunkSummary(
            terminal: .partial, failedFiles: 1, notAttemptedFiles: 0,
            failureReason: .insufficientSpace, errors: [], isDryRun: true
        )
        let permanent = systemJunkSummary(
            terminal: .partial, failedFiles: 1, notAttemptedFiles: 0,
            failureReason: .insufficientSpace, errors: [], mode: .permanentDelete
        )
        let zeroFailures = systemJunkSummary(
            terminal: .partial, failedFiles: 0, notAttemptedFiles: 1,
            failureReason: .insufficientSpace, errors: []
        )
        let spaceGuidance = "Some items could not be moved to Trash because the disk is full. Free up space, then scan again."

        XCTAssertNotEqual(dryRun.followUpGuidance, spaceGuidance)
        XCTAssertNotEqual(permanent.followUpGuidance, spaceGuidance)
        XCTAssertNotEqual(zeroFailures.followUpGuidance, spaceGuidance)
    }

    func testEnglishLookingDiskFullErrorDoesNotSelectSpecificGuidanceWithoutTypedReason() {
        let summary = systemJunkSummary(
            terminal: .partial,
            failedFiles: 1,
            notAttemptedFiles: 0,
            failureReason: nil,
            errors: ["Some items could not be moved because the disk is full"]
        )

        XCTAssertEqual(
            summary.followUpGuidance,
            "Already moved files remain in Trash. Scan again to review the remaining items; nothing else is moved automatically."
        )
    }

    func testEnglishAndKoreanBundlesContainLiteralInsufficientSpaceGuidance() throws {
        let expected = [
            "en": "Some items could not be moved to Trash because the disk is full. Free up space, then scan again.",
            "ko": "저장 공간이 부족해 일부 항목을 휴지통으로 옮기지 못했습니다. 공간을 확보한 뒤 다시 검사해 주세요.",
        ]

        for (locale, literal) in expected {
            let localizationURL = try XCTUnwrap(
                Bundle.main.url(forResource: locale, withExtension: "lproj"),
                "Missing \(locale).lproj from the app bundle"
            )
            let bundle = try XCTUnwrap(Bundle(url: localizationURL))
            XCTAssertEqual(
                bundle.localizedString(
                    forKey: "cleanupResult.remaining.insufficientSpace",
                    value: "__missing_insufficient_space__",
                    table: "Localizable"
                ),
                literal
            )
        }
    }

    private func systemJunkSummary(
        terminal: FfiSystemJunkCleanupTerminal,
        failedFiles: UInt64?,
        notAttemptedFiles: UInt64?,
        failureReason: FfiSystemJunkCleanupFailureReason?,
        errors: [String],
        isDryRun: Bool = false,
        mode: FfiDeletionMode = .trash,
        filesDeleted: UInt64 = 1
    ) -> CleanSummary {
        CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(
                filesDeleted: filesDeleted,
                plannedFiles: 3,
                isDryRun: isDryRun,
                bytesFreed: 0,
                logicalBytesRemoved: 0,
                availableCapacityDelta: 0,
                availableCapacityMeasured: false,
                bytesReadyToReclaim: 8,
                mode: mode,
                errors: errors,
                durationSecs: 0.1
            ),
            terminal: terminal,
            failedFiles: failedFiles,
            notAttemptedFiles: notAttemptedFiles,
            failureReason: failureReason
        ))
    }
}

// MARK: - CleanupResultViewTests

/// Tests for CleanupResultView — the reusable cleanup result screen (B3-08).
///
/// Verifies stat card formatting, duration display logic, error section behavior,
/// reclaimed percentage calculation, accessibility labels, and default property values.
final class CleanupResultViewTests: XCTestCase {

    // MARK: - Duration Formatting

    /// Calm only for a full success; partial or stopped runs are neutral, and only recovery asks for attention.
    func testResultColourFollowsTheConclusion() {
        func view(_ terminal: FfiSystemJunkCleanupTerminal, moved: UInt64, planned: UInt64) -> CleanupResultView {
            CleanupResultView(summary: CleanSummary(FfiSystemJunkCleanupResult(
                summary: FfiCleanupResult(filesDeleted: moved, plannedFiles: planned, isDryRun: false, bytesFreed: 0,
                    logicalBytesRemoved: 0, availableCapacityDelta: 0, availableCapacityMeasured: false,
                    bytesReadyToReclaim: 8, mode: .trash, errors: [], durationSecs: 1),
                terminal: terminal, failedFiles: planned - moved, notAttemptedFiles: 0, failureReason: nil)))
        }
        XCTAssertEqual(view(.completed, moved: 2, planned: 2).tone, .calm)
        XCTAssertEqual(view(.partial, moved: 1, planned: 2).tone, .neutral)
        XCTAssertEqual(view(.cancelled, moved: 1, planned: 2).tone, .neutral)
        XCTAssertEqual(view(.recoveryRequired, moved: 1, planned: 2).tone, .attention)
        // What moved, what failed and that the Trash still holds the space are said up front.
        let partial = view(.partial, moved: 1, planned: 2).summaryNote
        XCTAssertTrue(partial.contains("Items Moved to Trash: 1 · Failed: 1 · Not Attempted: 0"), partial)
        XCTAssertTrue(partial.contains("Empty the Trash to gain the space."), partial)
        XCTAssertFalse(view(.completed, moved: 2, planned: 2).summaryNote.contains("Failed"))
    }

    /// Nothing reached the Trash: no "Empty the Trash" line, there is no space to gain.
    func testAResultThatMovedNothingDoesNotAskToEmptyTheTrash() {
        let none = CleanupResultView(summary: CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 0, plannedFiles: 2, isDryRun: false, bytesFreed: 0,
                logicalBytesRemoved: 0, availableCapacityDelta: 0, availableCapacityMeasured: false,
                bytesReadyToReclaim: 0, mode: .trash, errors: ["x"], durationSecs: 1),
            terminal: .partial, failedFiles: 2, notAttemptedFiles: 0, failureReason: nil)))
        XCTAssertFalse(none.summaryNote.contains("Empty the Trash"), none.summaryNote)
    }

    /// A run that removed nothing is not "partially completed"; a stop keeps its own title.
    func testAResultThatRemovedNothingSaysSo() {
        func summary(_ terminal: FfiSystemJunkCleanupTerminal) -> CleanSummary {
            CleanSummary(FfiSystemJunkCleanupResult(
                summary: FfiCleanupResult(filesDeleted: 0, plannedFiles: 2, isDryRun: false, bytesFreed: 0,
                    logicalBytesRemoved: 0, availableCapacityDelta: 0, availableCapacityMeasured: false,
                    bytesReadyToReclaim: 0, mode: .trash, errors: ["x"], durationSecs: 1),
                terminal: terminal, failedFiles: 2, notAttemptedFiles: 0, failureReason: nil))
        }
        XCTAssertEqual(summary(.partial).completionTitle, "Nothing Was Cleaned")
        XCTAssertEqual(summary(.cancelled).completionTitle, "Cleanup Stopped")
        // A tool without a typed outcome (Downloads) shows the same title on its card.
        let plain = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 1, errors: ["x"],
                                 plannedFiles: 2, mode: .trash)
        XCTAssertEqual(CleanupResultView(summary: plain).displayTitle, "Nothing Was Cleaned")
    }

    func testDurationFormattingSubSecond() {
        // Sub-second durations should display in milliseconds
        let summary = CleanSummary(filesDeleted: 1, bytesFreed: 100, durationSecs: 0.045, errors: [])
        _ = CleanupResultView(summary: summary)
        // Access the formatted duration via reflection-safe pattern
        XCTAssertEqual(summary.durationSecs * 1000, 45.0, accuracy: 0.1)
    }

    func testDurationFormattingSeconds() {
        // 1-60s should display with 1 decimal place
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 1000, durationSecs: 12.3, errors: [])
        let formatted = String(format: "%.1fs", summary.durationSecs)
        XCTAssertEqual(formatted, "12.3s")
    }

    func testDurationFormattingMinutes() {
        // 60s+ should display as Xm Ys
        let durationSecs = 185.7
        let minutes = Int(durationSecs) / 60
        let seconds = Int(durationSecs) % 60
        let formatted = "\(minutes)m \(seconds)s"
        XCTAssertEqual(formatted, "3m 5s")
    }

    func testDurationFormattingExactlyOneSecond() {
        let durationSecs = 1.0
        let formatted = String(format: "%.1fs", durationSecs)
        XCTAssertEqual(formatted, "1.0s")
    }

    func testDurationFormattingExactlyOneMinute() {
        let durationSecs = 60.0
        let minutes = Int(durationSecs) / 60
        let seconds = Int(durationSecs) % 60
        let formatted = "\(minutes)m \(seconds)s"
        XCTAssertEqual(formatted, "1m 0s")
    }

    func testDurationFormattingBoundarySubSecond() {
        // 0.999s should still be sub-second
        let durationSecs = 0.999
        XCTAssertTrue(durationSecs < 1.0)
        let ms = String(format: "%.0fms", durationSecs * 1000)
        XCTAssertEqual(ms, "999ms")
    }

    // MARK: - Default Properties

    func testDefaultTitle() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary)
        XCTAssertEqual(view.title, "Cleanup Complete")
    }

    /// The success glyph sits inside the state card's emblem tile, so it is the bare checkmark.
    func testDefaultIcon() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary)
        XCTAssertEqual(view.icon, "checkmark")
    }

    func testDefaultAccentColor() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary)
        XCTAssertEqual(view.accentColor, Theme.accent)
    }

    func testDefaultOriginalSizeIsNil() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary)
        XCTAssertNil(view.originalSize)
    }

    /// Scanning again is the screen's result bar; the completion card has no action it could
    /// call. (Checked without reading the source: the repo sits in Documents, so a read from the
    /// sandboxed test host raised a privacy prompt on every rebuild.)
    func testTheCompletionCardHasNoScanAgainButtonOfItsOwn() {
        let view = CleanupResultView(summary: CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: []))
        let actions = Mirror(reflecting: view).children.filter { String(describing: type(of: $0.value)).contains("->") }
        XCTAssertEqual(actions.map(\.label), [])
    }

    // MARK: - Custom Properties

    func testCustomTitle() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary, title: "Trash Emptied")
        XCTAssertEqual(view.title, "Trash Emptied")
    }

    func testCustomIcon() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary, icon: "trash.circle.fill")
        XCTAssertEqual(view.icon, "trash.circle.fill")
    }

    func testCustomAccentColor() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary, accentColor: Theme.emerald)
        XCTAssertEqual(view.accentColor, Theme.emerald)
    }

    func testOriginalSizeProvided() {
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 500, durationSecs: 1.0, errors: [])
        let view = CleanupResultView(summary: summary, originalSize: 1000)
        XCTAssertEqual(view.originalSize, 1000)
    }

    // MARK: - Reclaimed Percentage Calculation

    func testReclaimedPercentageFull() {
        let bytesFreed: UInt64 = 1000
        let original: UInt64 = 1000
        let fraction = min(Double(bytesFreed) / Double(original), 1.0)
        XCTAssertEqual(Int(fraction * 100), 100)
    }

    func testReclaimedPercentagePartial() {
        let bytesFreed: UInt64 = 750
        let original: UInt64 = 1000
        let fraction = min(Double(bytesFreed) / Double(original), 1.0)
        XCTAssertEqual(Int(fraction * 100), 75)
    }

    func testReclaimedPercentageZero() {
        let bytesFreed: UInt64 = 0
        let original: UInt64 = 1000
        let fraction = min(Double(bytesFreed) / Double(original), 1.0)
        XCTAssertEqual(Int(fraction * 100), 0)
    }

    func testReclaimedPercentageCappedAtHundred() {
        // Edge case: bytesFreed exceeds original (unlikely but defensive)
        let bytesFreed: UInt64 = 1500
        let original: UInt64 = 1000
        let fraction = min(Double(bytesFreed) / Double(original), 1.0)
        XCTAssertEqual(fraction, 1.0, "Percentage should be capped at 100%")
    }

    func testReclaimedPercentageSmallFraction() {
        let bytesFreed: UInt64 = 1
        let original: UInt64 = 1000
        let fraction = min(Double(bytesFreed) / Double(original), 1.0)
        XCTAssertEqual(Int(fraction * 100), 0, "Less than 1% should round to 0")
    }

    // MARK: - Error Section Logic

    func testNoErrorsEmpty() {
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 1000, durationSecs: 1.0, errors: [])
        XCTAssertTrue(summary.errors.isEmpty)
        XCTAssertTrue(summary.isSuccess)
    }

    func testSingleErrorGrammar() {
        let errors = ["Permission denied"]
        let text = "\(errors.count) \(errors.count == 1 ? "error" : "errors") occurred"
        XCTAssertEqual(text, "1 error occurred")
    }

    func testMultipleErrorsGrammar() {
        let errors = ["Permission denied", "File locked"]
        let text = "\(errors.count) \(errors.count == 1 ? "error" : "errors") occurred"
        XCTAssertEqual(text, "2 errors occurred")
    }

    // MARK: - Accessibility Summary

    func testAccessibilitySummarySuccess() {
        let summary = CleanSummary(filesDeleted: 42, bytesFreed: 1_073_741_824, durationSecs: 2.5, errors: [])
        var parts = ["Cleanup Complete"]
        parts.append("\(summary.filesDeleted) files removed")
        parts.append("\(summary.bytesFreed.formattedBytes) freed")
        parts.append("in 2.5s")
        let label = parts.joined(separator: ", ")
        XCTAssertEqual(label, "Cleanup Complete, 42 files removed, 1.07 GB freed, in 2.5s")
    }

    func testAccessibilitySummaryWithErrors() {
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 500_000, durationSecs: 0.5, errors: ["err1", "err2"])
        var parts = ["Cleanup Complete"]
        parts.append("\(summary.filesDeleted) files removed")
        parts.append("\(summary.bytesFreed.formattedBytes) freed")
        parts.append("in 0.5s")
        parts.append("\(summary.errors.count) errors")
        let label = parts.joined(separator: ", ")
        XCTAssertTrue(label.contains("2 errors"))
    }

    func testPreviewAccessibilityUsesPreviewTitleAndWouldRemoveLanguage() {
        let summary = CleanSummary(FfiCleanupResult(
            filesDeleted: 0,
            plannedFiles: 2,
            isDryRun: true,
            bytesFreed: 1_024,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .permanentDelete,
            errors: [],
            durationSecs: 0
        ))
        let view = CleanupResultView(summary: summary)

        XCTAssertTrue(view.accessibilitySummary.hasPrefix("Cleanup Preview, Would Remove: 2"))
        XCTAssertFalse(view.accessibilitySummary.contains("Cleanup Complete"))
    }

    // MARK: - Stat Card Values

    func testStatCardFilesDeleted() {
        let summary = CleanSummary(filesDeleted: 1_547, bytesFreed: 0, durationSecs: 0, errors: [])
        XCTAssertEqual("\(summary.filesDeleted)", "1547")
    }

    func testStatCardBytesFreedFormatting() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 4_831_838_208, durationSecs: 0, errors: [])
        let formatted = summary.bytesFreed.formattedBytes
        XCTAssertTrue(formatted.contains("GB"), "4.5GB should be formatted with GB unit")
    }

    func testStatCardZeroFiles() {
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        XCTAssertEqual("\(summary.filesDeleted)", "0")
    }

    func testStatCardLargeFileCount() {
        let summary = CleanSummary(filesDeleted: 50_000, bytesFreed: 0, durationSecs: 0, errors: [])
        XCTAssertEqual("\(summary.filesDeleted)", "50000")
    }

    // MARK: - View Construction

    func testViewConstructionMinimalParams() {
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 1024, durationSecs: 0.5, errors: [])
        let view = CleanupResultView(summary: summary)
        XCTAssertNotNil(view.body)
    }

    func testViewConstructionAllParams() {
        let summary = CleanSummary(filesDeleted: 100, bytesFreed: 1_073_741_824, durationSecs: 5.0, errors: ["err"])
        let view = CleanupResultView(
            summary: summary,
            title: "Custom Title",
            icon: "star.fill",
            accentColor: Theme.emerald,
            originalSize: 2_147_483_648
        )
        XCTAssertEqual(view.title, "Custom Title")
        XCTAssertEqual(view.icon, "star.fill")
        XCTAssertEqual(view.accentColor, Theme.emerald)
        XCTAssertEqual(view.originalSize, 2_147_483_648)
    }
}

// MARK: - CleanupResultIntegrationTests

/// Tests for CleanupResultView integration with existing cleanup flows (B3-08).
///
/// Verifies that ScanCleanFlowView and TrashBinsView correctly use
/// CleanupResultView for their completed states.
final class CleanupResultIntegrationTests: XCTestCase {

    func testCleanSummaryIsSuccessWhenNoErrors() {
        let summary = CleanSummary(filesDeleted: 42, bytesFreed: 1_073_741_824, durationSecs: 2.5, errors: [])
        XCTAssertTrue(summary.isSuccess)
    }

    func testCleanSummaryNotSuccessWithErrors() {
        let summary = CleanSummary(filesDeleted: 10, bytesFreed: 100, durationSecs: 0.1, errors: ["err"])
        XCTAssertFalse(summary.isSuccess)
    }

    func testCleanSummaryBytesFreedFormatsCorrectly() {
        // Tests the UInt64.formattedBytes used by stat cards
        let gb: UInt64 = 1_073_741_824
        XCTAssertTrue(gb.formattedBytes.contains("GB"))

        let mb: UInt64 = 536_870_912
        XCTAssertTrue(mb.formattedBytes.contains("MB"))

        let kb: UInt64 = 524_288
        XCTAssertTrue(kb.formattedBytes.contains("KB"))
    }

    func testCleanSummaryZeroBytesFreed() {
        let zero: UInt64 = 0
        XCTAssertEqual(zero.formattedBytes, "0 bytes")
    }

    func testFlowStateCompletedExists() {
        typealias State = ScanCleanFlowView<String, Text>.FlowState
        let completed: State = .completed
        XCTAssertEqual(completed, .completed)
    }

    func testScanCleanFlowGuardsEmptySelectedPaths() {
        // Cleaning should not proceed with empty selectedPaths (guarded in performClean)
        let emptyPaths: Set<String> = []
        XCTAssertTrue(emptyPaths.isEmpty, "Empty path set should guard against cleanup")
    }

    func testTrashBinsCustomTitleUsed() {
        // Verify the title "Trash Emptied" matches what TrashBinsView passes
        let expected = "Trash Emptied"
        let summary = CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        let view = CleanupResultView(summary: summary, title: expected, icon: "trash.circle.fill")
        XCTAssertEqual(view.title, expected)
        XCTAssertEqual(view.icon, "trash.circle.fill")
    }
}

// MARK: - Purge-style cleaning and completion (2026-11-19)

/// The cleaning and completion pieces ported from Purge (MIT): a size comparison with generic
/// anchors, "done in", the completion figure and caption per mode, the count-up figure, and
/// the confirmation's "to be freed" line.
final class CleanupExperienceTests: XCTestCase {
    private let mb: UInt64 = 1024 * 1024
    private let gb: UInt64 = 1024 * 1024 * 1024

    /// Purge's rules: nothing under 5 MB, the same size always the same line, and no product
    /// names (generic anchors only).
    func testTheSizeComparisonFollowsPurgesRulesWithGenericAnchors() throws {
        XCTAssertNil(SizeComparison.line(for: 4 * mb), "below 5 MB the size says enough")
        let line = try XCTUnwrap(SizeComparison.line(for: 9 * gb))
        XCTAssertEqual(SizeComparison.line(for: 9 * gb)?.text, line.text, "the same size, the same line")
        XCTAssertTrue(line.text.hasPrefix("Room for "), line.text)
        for name in ["Chrome", "Slack", "Photoshop", "Xcode", "Logic", "GTA", "MacBook"] {
            for bytes in [6 * mb, 90 * mb, 1 * gb, 9 * gb, 60 * gb, 400 * gb, 3_000 * gb] {
                XCTAssertFalse(SizeComparison.line(for: bytes)?.text.contains(name) ?? false, "\(bytes): \(name)")
            }
        }
        XCTAssertEqual(SizeComparison.line(for: 8 * gb)?.text, "Room for 2 HD movies")
    }

    func testTheTimeTakenReadsLikePurges() {
        XCTAssertEqual(CleanupResultView.doneInText(seconds: 0.34), "Done in 0.3 seconds")
        XCTAssertEqual(CleanupResultView.doneInText(seconds: 12.4), "Done in 12 seconds")
        XCTAssertEqual(CleanupResultView.doneInText(seconds: 83), "Done in 1 minute, 23 seconds")
    }

    /// The big figure is what the run removed, said in the words of its mode; a preview or a
    /// run that removed nothing shows no figure.
    func testTheCompletionFigureAndItsCaptionFollowTheMode() {
        func view(_ mode: FfiDeletionMode, deleted: UInt64, trash: UInt64, dryRun: Bool = false) -> CleanupResultView {
            CleanupResultView(summary: CleanSummary(filesDeleted: 2, bytesFreed: deleted + trash, durationSecs: 1,
                errors: [], plannedFiles: 2, isDryRun: dryRun, logicalBytesRemoved: deleted + trash,
                bytesReadyToReclaim: trash, mode: mode))
        }
        XCTAssertEqual(view(.permanentDelete, deleted: 3 * gb, trash: 0).heroBytes, 3 * gb)
        XCTAssertEqual(view(.permanentDelete, deleted: 3 * gb, trash: 0).heroCaption, "Deleted at once")
        XCTAssertEqual(view(.trash, deleted: 0, trash: 2 * gb).heroCaption, "Moved to the Trash")
        XCTAssertEqual(view(.permanentDelete, deleted: 1 * gb, trash: 1 * gb).heroCaption,
                       "Deleted at once and moved to the Trash")
        XCTAssertNil(view(.trash, deleted: 0, trash: 0).heroBytes, "nothing removed, no figure")
        XCTAssertNil(view(.permanentDelete, deleted: 1 * gb, trash: 0, dryRun: true).heroBytes, "a preview removed nothing")
    }

    /// The core receipt of a Trash run (Large Files, Downloads, Duplicates, Similar Images) says
    /// nothing was removed logically; what it moved is still the figure.
    func testATrashReceiptShowsWhatItMoved() {
        let view = CleanupResultView(summary: CleanSummary(filesDeleted: 2, bytesFreed: 0, durationSecs: 1, errors: [],
            plannedFiles: 2, logicalBytesRemoved: 0, bytesReadyToReclaim: 2 * gb, mode: .trash))
        XCTAssertEqual(view.heroBytes, 2 * gb)
        XCTAssertEqual(view.heroCaption, "Moved to the Trash")
    }

    /// Nothing is freed until the Trash is emptied, so the comparison says so.
    func testTheComparisonForTheTrashWaitsForTheTrashToBeEmptied() {
        XCTAssertEqual(SizeComparison.line(for: 8 * gb, afterEmptyingTrash: true)?.text,
                       "Room for 2 HD movies once the Trash is emptied")
        XCTAssertEqual(SizeComparison.line(for: 8 * gb, afterEmptyingTrash: false)?.text, "Room for 2 HD movies")
    }

    /// A cache cleanup takes milliseconds; Purge never says "0.0 seconds".
    func testAnInstantCleanupReadsATenthOfASecond() {
        XCTAssertEqual(CleanupResultView.doneInText(seconds: 0.03), "Done in 0.1 seconds")
    }

    func testAChipIsReadWithTheRightNumber() {
        XCTAssertEqual(ResultHeader.chipAccessibilityLabel(title: "Videos", count: 1), "Videos, 1 item")
        XCTAssertEqual(ResultHeader.chipAccessibilityLabel(title: "Videos", count: 2), "Videos, 2 items")
    }

    /// The running figure is the share of items done times the planned size, never past it;
    /// without progress from the engine the planned size stays still.
    func testTheCountUpFollowsProgressAndStopsAtThePlannedSize() {
        XCTAssertEqual(CleaningProgressView.shownBytes(planned: 100, fraction: 0.5), 50)
        XCTAssertEqual(CleaningProgressView.shownBytes(planned: 100, fraction: 1.7), 100)
        XCTAssertEqual(CleaningProgressView.shownBytes(planned: 100, fraction: -1), 0)
        XCTAssertEqual(CleaningProgressView.shownBytes(planned: 100, fraction: nil), 100)
    }

    /// The confirmation says what the run frees, in the words of its mode.
    func testTheConfirmationSaysWhatWillBeFreed() {
        func confirmation(_ items: [(UInt64, Bool)]) -> ScanCleanConfirmation {
            ScanCleanConfirmation(id: UUID(), items: items.enumerated().map {
                .init(id: "\($0.offset)", name: "n", location: "l", bytes: $0.element.0, trash: $0.element.1)
            }, logicalBytes: items.reduce(0) { $0 + $1.0 })
        }
        let decimalGB: UInt64 = 1_000_000_000  // sizes are shown in decimal units
        // What the person chose and is about to clean: "X to free", as every header says.
        XCTAssertEqual(confirmation([(2 * decimalGB, false)]).freedLine, "2 GB to free")
        XCTAssertEqual(confirmation([(decimalGB, true)]).freedLine, "Moving 1 GB to the Trash")
        XCTAssertEqual(confirmation([(2 * decimalGB, false), (decimalGB, true)]).freedLine,
                       "Moving 1 GB to the Trash, 2 GB to free")
    }

    /// User decision 2026-11-29: an amount reads "X to free" once chosen and "Up to X can be freed"
    /// before; "recoverable" and "reclaimable" are on no screen of the App Store version.
    func testNoScreenSaysRecoverableOrReclaimable() throws {
        let app = SourceContractResources.root.appendingPathComponent("EmeraldCore")
        let table = try Data(contentsOf: app.appendingPathComponent("Resources/en.lproj/Localizable.strings"))
        let strings = try XCTUnwrap(PropertyListSerialization.propertyList(from: table, format: nil) as? [String: String])
        // Tools the App Store version does not show.
        let hidden: Set<String> = ["InstallersView.swift", "UniversalBinariesView.swift", "IosBackupsView.swift",
                                   "PrivacyTracesView.swift"]
        let literal = try NSRegularExpression(pattern: #""([A-Za-z][A-Za-z0-9_.]+)""#)
        var shown = Set<String>()
        let files = try XCTUnwrap(FileManager.default.enumerator(at: app, includingPropertiesForKeys: nil))
        for case let url as URL in files where url.pathExtension == "swift" && !hidden.contains(url.lastPathComponent) {
            let source = try String(contentsOf: url, encoding: .utf8)
            for match in literal.matches(in: source, range: NSRange(source.startIndex..., in: source)) {
                let key = (source as NSString).substring(with: match.range(at: 1))
                if strings[key] != nil { shown.insert(key) }
            }
        }
        let offenders = shown.filter {
            strings[$0]!.range(of: "recoverable|reclaimable", options: [.regularExpression, .caseInsensitive]) != nil
        }
        XCTAssertEqual(offenders.sorted(), [])
    }

    /// Every primary that acts on a selection carries its size, as Purge's does
    /// ("Clean Selected (4.55 GB)"); nothing to act on, or no size, leaves the title alone.
    /// The titles already end on their count ("Delete (2)"), so the size follows a dot,
    /// never a second pair of brackets.
    func testThePrimaryCarriesTheSizeItActsOn() {
        XCTAssertEqual(ResultAction(title: "Delete (2)", bytes: 2_300_000_000) {}.label, "Delete (2) · 2.3 GB")
        XCTAssertEqual(ResultAction(title: "Clean", bytes: 0) {}.label, "Clean")
        XCTAssertEqual(ResultAction(title: "Refresh") {}.label, "Refresh")
    }

    /// Rows sit under their category, the largest category first and the largest row first in
    /// it; rows without a category form one untitled group.
    func testTheConfirmationGroupsRowsByCategoryLargestFirst() {
        func item(_ id: String, _ bytes: UInt64, _ group: String?) -> ScanCleanConfirmation.Item {
            .init(id: id, name: id, location: "l", bytes: bytes, trash: false, group: group)
        }
        let groups = SystemJunkConfirmationSheet.groups([item("a1", 1, "A"), item("b", 5, "B"), item("a3", 3, "A")])
        XCTAssertEqual(groups.map(\.title), ["B", "A"])
        XCTAssertEqual(groups.map(\.bytes), [5, 4])
        XCTAssertEqual(groups[1].items.map(\.id), ["a3", "a1"])
        let plain = SystemJunkConfirmationSheet.groups([item("x", 1, nil), item("y", 2, nil)])
        XCTAssertEqual(plain.map(\.title), [nil])
        XCTAssertEqual(plain[0].items.map(\.id), ["x", "y"], "rows without a category keep their order")
    }
}

// MARK: - The common result header (2026-11-19)

/// Purge's Select All on a list that mixes Safe to clean and Check first rows, ported with its
/// tests (PurgeTests/SafeFirstSelectAllTests.swift, MIT): one click never sweeps in a Check first
/// row; a second click on a link that names the count and size does.
final class SafeFirstSelectAllTests: XCTestCase {
    private func entry(_ key: String, safe: Bool, selected: Bool = false, bytes: UInt64 = 100) -> SafeFirstSelectAll.Entry {
        .init(key: key, isSafe: safe, isSelected: selected, bytes: bytes)
    }

    func testOnAllTheCheckboxSelectsOnlySafeRows() {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true), entry("b", safe: false), entry("c", safe: true)], filter: .all)
        XCTAssertEqual(model.title, "Select All Safe")
        XCTAssertTrue(model.isEnabled)
        XCTAssertEqual(model.toggled(), .init(select: ["a", "c"]))
        XCTAssertNil(model.checkFirstLink)
    }

    func testTheLinkAppearsOnceEverySafeRowIsSelected() throws {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true, selected: true),
            entry("b", safe: false, bytes: 1_500_000_000), entry("c", safe: false, bytes: 500_000_000)], filter: .all)
        XCTAssertEqual(model.state, .mixed)
        let link = try XCTUnwrap(model.checkFirstLink)
        XCTAssertEqual(link.title, "Also select 2 Check first items (2 GB)")
        XCTAssertEqual(link.change, .init(select: ["b", "c"]))
    }

    func testTheLinkCountsOnlyUnselectedCheckFirstRows() throws {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true, selected: true),
            entry("b", safe: false, selected: true), entry("c", safe: false)], filter: .all)
        let link = try XCTUnwrap(model.checkFirstLink)
        XCTAssertTrue(link.title.hasPrefix("Also select 1 Check first item ("), link.title)
        XCTAssertEqual(link.change, .init(select: ["c"]))
    }

    func testWithEverythingSelectedTheCheckboxClearsTheList() {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true, selected: true), entry("b", safe: false, selected: true)], filter: .all)
        XCTAssertEqual(model.state, .all)
        XCTAssertEqual(model.title, "Select All")
        XCTAssertNil(model.checkFirstLink)
        XCTAssertEqual(model.toggled(), .init(deselect: ["a", "b"]))
    }

    func testWithOnlySafeRowsSelectedTheCheckboxClearsThem() {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true, selected: true), entry("b", safe: false)], filter: .all)
        XCTAssertEqual(model.toggled(), .init(deselect: ["a"]))
    }

    func testAHandPickedCheckFirstRowStaysWhenSafeRowsAreAdded() {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true), entry("b", safe: false, selected: true)], filter: .all)
        XCTAssertEqual(model.toggled(), .init(select: ["a"]))
    }

    func testOnlyCheckFirstRowsOnAllNeedTheLink() throws {
        let model = SafeFirstSelectAll(entries: [entry("b", safe: false), entry("c", safe: false)], filter: .all)
        XCTAssertFalse(model.isEnabled)
        let link = try XCTUnwrap(model.checkFirstLink)
        XCTAssertTrue(link.title.hasPrefix("Select 2 Check first items ("), link.title)
    }

    func testTheCheckFirstFilterSelectsEveryRow() {
        let model = SafeFirstSelectAll(entries: [entry("b", safe: false), entry("c", safe: false)], filter: .checkFirst)
        XCTAssertEqual(model.title, "Select All")
        XCTAssertTrue(model.isEnabled)
        XCTAssertEqual(model.toggled(), .init(select: ["b", "c"]))
        XCTAssertNil(model.checkFirstLink)
    }

    func testAnAllSafeListBehavesLikeAPlainSelectAll() {
        let model = SafeFirstSelectAll(entries: [entry("a", safe: true), entry("c", safe: true, selected: true)], filter: .all)
        XCTAssertEqual(model.title, "Select All")
        XCTAssertEqual(model.toggled(), .init(select: ["a"]))
        XCTAssertNil(model.checkFirstLink)
    }

    func testAnEmptyListIsDisabled() {
        XCTAssertFalse(SafeFirstSelectAll(entries: [], filter: .all).isEnabled)
        XCTAssertFalse(SafeFirstSelectAll(entries: [], filter: .safe).isEnabled)
    }

    /// "N items · X to free" in every tool, deleted at once or moved to the Trash (user decision
    /// 2026-11-28; it said "recoverable" beside items deleted at once). A tool that frees nothing
    /// says only the count.
    func testTheSummaryCountsItemsAndWhatTheyFree() {
        XCTAssertEqual(ResultHeader.summary(count: 3, bytes: 4_550_000_000), "3 items · 4.55 GB to free")
        XCTAssertEqual(ResultHeader.summary(count: 1, bytes: 2_000), "1 item · 2 KB to free")
        XCTAssertEqual(ResultHeader.summary(count: 1, bytes: nil), "1 item")
        XCTAssertEqual(ResultHeader.summary(count: 2, bytes: 0), "2 items")
        XCTAssertEqual(ResultHeader.summary(count: 1000, bytes: nil), "1,000 items", "grouped like the chips' counts")
    }

    /// Chips and sort bind to a tool's enum through its raw value; a value that names no case
    /// leaves the selection as it is.
    func testAChipBindingReadsAndWritesTheEnumByItsRawValue() {
        var filter = SafetyFilter.all
        let binding = Binding(rawValue: Binding(get: { filter }, set: { filter = $0 }))
        XCTAssertEqual(binding.wrappedValue, "all")
        binding.wrappedValue = "safe"
        XCTAssertEqual(filter, .safe)
        binding.wrappedValue = "no such filter"
        XCTAssertEqual(filter, .safe)
    }

    /// A filter shows its kind; every row matches All.
    func testTheSafetyFilterMatchesItsKind() {
        XCTAssertTrue(SafetyFilter.all.matches(isSafe: false))
        XCTAssertTrue(SafetyFilter.safe.matches(isSafe: true))
        XCTAssertFalse(SafetyFilter.safe.matches(isSafe: false))
        XCTAssertTrue(SafetyFilter.checkFirst.matches(isSafe: false))
    }
}

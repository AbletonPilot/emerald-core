import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

final class SystemJunkCategoryGroupTests: XCTestCase {
    func testCategoryGroupIdentityUsesItsSafeCategoryLabel() {
        let group = CategoryGroup(
            category: "User Caches",
            files: [redactedRow(id: "opaque-a", name: "cache.data", location: "Caches", size: 100)],
            totalSize: 100
        )

        XCTAssertEqual(group.id, "User Caches")
        XCTAssertEqual(group.files.first?.id, "opaque-a")
        XCTAssertEqual(group.files.first?.displayName, "cache.data")
        XCTAssertEqual(group.files.first?.path, "Caches")
    }

    func testReviewGroupingContainsOnlyTheTwoPublishedCategories() {
        let groups = makeGroups(from: review(items: [
            item(id: "cache-a", name: "a.cache", location: "Caches", size: 500, category: .userCache),
            item(id: "log-a", name: "a.log", location: "Logs", size: 200, category: .userLog),
            item(id: "cache-b", name: "b.cache", location: "Caches", size: 300, category: .userCache),
        ]))

        XCTAssertEqual(groups.map(\.category), ["User Caches", "User Logs"])
        XCTAssertEqual(groups.map(\.totalSize), [800, 200])
    }

    func testReviewGroupingSortsRowsLargestFirstWithoutRecoveringRawPaths() {
        let groups = makeGroups(from: review(items: [
            item(id: "small", name: "small.cache", location: "Caches", size: 10, category: .userCache),
            item(id: "large", name: "large.cache", location: "Caches", size: 1_000, category: .userCache),
            item(id: "medium", name: "medium.cache", location: "Caches", size: 500, category: .userCache),
        ]))

        XCTAssertEqual(groups.first?.files.map(\.id), ["large", "medium", "small"])
        XCTAssertEqual(Set(groups.first?.files.map(\.path) ?? []), ["Caches"])
        XCTAssertFalse(groups.first?.files.contains { $0.path.contains("/") } == true)
    }

    func testEmptyReviewProducesNoGroups() {
        XCTAssertTrue(makeGroups(from: review(items: [])).isEmpty)
    }

    private func makeGroups(from review: FfiSystemJunkReview) -> [CategoryGroup] {
        Dictionary(grouping: review.items, by: \.category)
            .map { category, items in
                CategoryGroup(
                    category: category.systemJunkLabel,
                    files: items.map { item in
                        redactedRow(
                            id: item.candidateId,
                            name: item.displayName,
                            location: item.locationLabel,
                            size: item.size,
                            category: category.systemJunkLabel
                        )
                    }.sorted { $0.size > $1.size },
                    totalSize: items.reduce(0) { $0 + $1.size }
                )
            }
            .sorted { $0.totalSize > $1.totalSize }
    }

    private func redactedRow(
        id: String,
        name: String,
        location: String,
        size: UInt64,
        category: String = "User Caches"
    ) -> FileRowItem {
        FileRowItem(
            id: id,
            displayName: name,
            locationLabel: location,
            size: size,
            category: category
        )
    }
}

final class SystemJunkReviewContractTests: XCTestCase {
    func testCategorySelectionNamesItsLocalizedCategory() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Cleanup/SystemJunkView.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains(".accessibilityLabel(Text(verbatim: group.category))"),
                      "A category checkbox must not be announced only as unchecked/checked")
    }

    func testReviewPublishesOpaqueIdentityAndSafeDisplayMetadata() {
        let candidate = item(
            id: "opaque-candidate-7",
            name: "browser-cache.data",
            location: "Caches",
            size: 524_288,
            category: .userCache
        )
        let result = review(items: [candidate])

        XCTAssertEqual(result.items.first?.candidateId, "opaque-candidate-7")
        XCTAssertEqual(result.items.first?.displayName, "browser-cache.data")
        XCTAssertEqual(result.items.first?.locationLabel, "Caches")
        XCTAssertFalse(result.items.first?.candidateId.contains("/") == true)
        XCTAssertFalse(result.items.first?.locationLabel.contains("/") == true)
        XCTAssertEqual(result.totalSize, 524_288)
    }

    func testPartialCoverageIsVisibleAndTyped() {
        let coverage = FfiStorageCoverage(
            terminal: .partial,
            issueReasons: [.permissionDenied, .inputUnavailable],
            reviewedEntries: 18,
            unavailableEntries: 2,
            skippedEntries: 1
        )

        let presentation = StorageCoveragePresentation(coverage: coverage)

        XCTAssertTrue(presentation.isVisible)
        XCTAssertFalse(presentation.claimsCompleteCoverage)
        XCTAssertEqual(presentation.terminal, .partial)
        XCTAssertEqual(presentation.issueReasons, [.permissionDenied, .inputUnavailable])
        XCTAssertEqual(presentation.unavailableEntries, 2)
    }

    func testCompleteCoverageDoesNotShowAFalseWarning() {
        let presentation = StorageCoveragePresentation(coverage: FfiStorageCoverage(
            terminal: .completed,
            issueReasons: [],
            reviewedEntries: 10,
            unavailableEntries: 0,
            skippedEntries: 0
        ))

        XCTAssertTrue(presentation.claimsCompleteCoverage)
        XCTAssertFalse(presentation.isVisible)
    }

    func testOnlyUserCacheAndUserLogCategoriesHaveProductLabels() {
        XCTAssertEqual(FfiSystemJunkCategory.userCache.systemJunkLabel, "User Caches")
        XCTAssertEqual(FfiSystemJunkCategory.userLog.systemJunkLabel, "User Logs")
    }
}

final class SystemJunkRoutingTests: XCTestCase {
    func testSystemJunkRemainsInTheCleanupProductArea() {
        XCTAssertEqual(SidebarSection.systemJunk.rawValue, "System Junk")
        XCTAssertEqual(SidebarSection.systemJunk.icon, "trash.circle")
        XCTAssertEqual(SidebarSection.systemJunk.group, .cleanup)
        XCTAssertTrue(SidebarGroup.cleanup.items.contains(.systemJunk))
    }
}

final class SystemJunkReviewPresentationTests: XCTestCase {
    func testSummaryUsesSingularFileAndCategoryForOneResult() {
        let result = review(items: [item(id: "one", name: "one.log", location: "Logs", size: 1, category: .userLog)])
        XCTAssertEqual(SystemJunkReviewPresentation(review: result).summary, "1 file in 1 category")
    }

    func testSummaryKeepsSingleCategoryForMultipleFiles() {
        let result = review(items: [
            item(id: "one", name: "one.log", location: "Logs", size: 1, category: .userLog),
            item(id: "two", name: "two.log", location: "Logs", size: 1, category: .userLog),
        ])
        XCTAssertEqual(SystemJunkReviewPresentation(review: result).summary, "2 files in 1 category")
    }

    func testSummaryCountsDistinctCategoriesAndHandlesZero() {
        let result = review(items: [
            item(id: "one", name: "one.log", location: "Logs", size: 1, category: .userLog),
            item(id: "two", name: "two.cache", location: "Caches", size: 1, category: .userCache),
        ])
        XCTAssertEqual(SystemJunkReviewPresentation(review: result).summary, "2 files in 2 categories")
        XCTAssertEqual(SystemJunkReviewPresentation(review: review(items: [])).summary, "0 files in 0 categories")
    }

    func testCompleteEmptyReviewOffersRescanNotSelectionOrCleanupSuccess() {
        let presentation = SystemJunkReviewPresentation(review: review(items: []))
        XCTAssertTrue(presentation.isCompleteEmptyReview)
        XCTAssertEqual(presentation.statusDescription, "No cleanup needed. Scan Again to check for new files.")
        XCTAssertEqual(presentation.emptyTitle, "No eligible junk found")
    }

    func testIncompleteEmptyReviewNeverClaimsNothingNeedsCleanup() {
        let coverages: [FfiStorageCoverage] = [
            coverage(terminal: .partial),
            coverage(terminal: .cancelled),
            coverage(terminal: .unsupported),
            coverage(issues: [.permissionDenied]),
            coverage(unavailable: 1),
            coverage(skipped: 1),
        ]
        for coverage in coverages {
            let result = FfiSystemJunkReview(items: [], totalSize: 0, coverage: coverage, cleanupAvailable: false)
            let presentation = SystemJunkReviewPresentation(review: result)
            XCTAssertFalse(presentation.isCompleteEmptyReview)
            XCTAssertEqual(presentation.statusDescription, "Review the scan limitations, then scan again.")
            XCTAssertEqual(presentation.emptyTitle, "No reviewable items in this scan")
            XCTAssertTrue(presentation.emptyDetail.contains("not fully checked"))
        }
    }

    func testNonemptyReviewStillExplainsSelectionEvenWithPartialCoverage() {
        let source = review(items: [item(id: "one", name: "one.log", location: "Logs", size: 1, category: .userLog)])
        let result = FfiSystemJunkReview(items: source.items, totalSize: 1,
            coverage: coverage(terminal: .partial), cleanupAvailable: true)
        XCTAssertEqual(SystemJunkReviewPresentation(review: result).statusDescription,
            "Review the results and select items to clean")
    }

    private func coverage(
        terminal: FfiScanTerminal = .completed,
        issues: [FfiScanIssueReason] = [],
        unavailable: UInt64 = 0,
        skipped: UInt64 = 0
    ) -> FfiStorageCoverage {
        FfiStorageCoverage(terminal: terminal, issueReasons: issues, reviewedEntries: 0,
            unavailableEntries: unavailable, skippedEntries: skipped)
    }
}

private func item(
    id: String,
    name: String,
    location: String,
    size: UInt64,
    category: FfiSystemJunkCategory
) -> FfiSystemJunkItem {
    FfiSystemJunkItem(
        candidateId: id,
        displayName: name,
        locationLabel: location,
        size: size,
        category: category,
        defaultSelected: true
    )
}

private func review(items: [FfiSystemJunkItem]) -> FfiSystemJunkReview {
    FfiSystemJunkReview(
        items: items,
        totalSize: items.reduce(0) { $0 + $1.size },
        coverage: FfiStorageCoverage(
            terminal: .completed,
            issueReasons: [],
            reviewedEntries: UInt64(items.count),
            unavailableEntries: 0,
            skippedEntries: 0
        ),
        cleanupAvailable: true
    )
}

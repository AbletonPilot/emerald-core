import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Coverage for the result-export pipeline: the pure ``ResultExporter``
/// (CSV escaping / JSON shape) and each view model's `exportTable()` mapping.
final class ExportTests: XCTestCase {

    // MARK: - ResultExporter: CSV

    func testCSV_headersThenRows() {
        let table = ExportTable(headers: ["A", "B"], rows: [["1", "2"], ["3", "4"]])
        XCTAssertEqual(ResultExporter.csv(table), "A,B\n1,2\n3,4")
    }

    func testCSV_escapesCommaQuoteAndNewline() {
        let table = ExportTable(
            headers: ["Path", "Note"],
            rows: [["/a, b/c", "say \"hi\""], ["plain", "line\nbreak"]]
        )
        let csv = ResultExporter.csv(table)
        XCTAssertTrue(csv.contains("\"/a, b/c\""), "comma field is quoted")
        XCTAssertTrue(csv.contains("\"say \"\"hi\"\"\""), "embedded quotes are doubled")
        XCTAssertTrue(csv.contains("\"line\nbreak\""), "newline field is quoted")
        // Stronger than a bare substring check: the embedded LF must stay inside
        // its quoted field, attached to its row, never splitting the record.
        XCTAssertTrue(csv.contains("plain,\"line\nbreak\""), "newline field stays on its row")
    }

    func testCSV_quotesCarriageReturnAndCRLF() {
        // Swift fuses CR+LF into a single grapheme cluster; the escaper must
        // still quote it (regression lock for the unicodeScalars fix).
        let table = ExportTable(headers: ["V"], rows: [["a\r\nb"], ["c\rd"]])
        let csv = ResultExporter.csv(table)
        XCTAssertTrue(csv.contains("\"a\r\nb\""), "CRLF field is quoted")
        XCTAssertTrue(csv.contains("\"c\rd\""), "lone CR field is quoted")
    }

    func testCSV_emptyRows_isHeaderOnly() {
        XCTAssertEqual(ResultExporter.csv(ExportTable(headers: ["X"], rows: [])), "X")
    }

    // MARK: - ResultExporter: JSON

    func testJSON_isArrayOfHeaderKeyedObjects() throws {
        let table = ExportTable(headers: ["name", "size"], rows: [["a", "10"]])
        let parsed = try JSONSerialization.jsonObject(
            with: Data(ResultExporter.json(table).utf8)) as? [[String: String]]
        XCTAssertEqual(parsed?.count, 1)
        XCTAssertEqual(parsed?.first?["name"], "a")
        XCTAssertEqual(parsed?.first?["size"], "10")
    }

    func testJSON_emptyRows_isEmptyArray() {
        XCTAssertEqual(ResultExporter.json(ExportTable(headers: ["X"], rows: [])), "[]")
    }

    // MARK: - serialize() dispatch + format metadata

    func testSerialize_dispatchesByFormat() {
        let table = ExportTable(headers: ["A"], rows: [["1"]])
        XCTAssertEqual(ResultExporter.serialize(table, as: .csv), ResultExporter.csv(table))
        XCTAssertEqual(ResultExporter.serialize(table, as: .json), ResultExporter.json(table))
    }

    func testExportFormat_extensions() {
        XCTAssertEqual(ExportFormat.csv.fileExtension, "csv")
        XCTAssertEqual(ExportFormat.json.fileExtension, "json")
        XCTAssertEqual(ExportFormat.allCases.count, 2)
    }

    // MARK: - View-model mappings

    @MainActor
    func testDuplicatesExportTable_oneSafeDisplayRowPerCandidateTaggingKeeper() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = FfiDuplicateScanResult(
            totalGroups: 1,
            totalWastedSpace: 100,
            scanDurationMs: 0,
            groups: [FfiDuplicateGroup(paths: ["/a", "/b"], fileCount: 2, fileSize: 50, bestPath: "/a")]
        )

        let table = vm.exportTable()
        XCTAssertEqual(table.headers, ["Group", "Name", "Location", "Size (bytes)", "Keeper"])
        XCTAssertEqual(
            table.rows,
            [
                ["1", "a", "Documents", "50", "yes"],
                ["1", "b", "Documents", "50", "no"],
            ]
        )
        XCTAssertFalse(table.headers.contains("Path"))
        XCTAssertFalse(table.rows.joined().contains(where: { $0.contains("/") }))
    }

    @MainActor
    func testDuplicatesExportTable_multipleGroups_incrementGroupIndex() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = FfiDuplicateScanResult(
            totalGroups: 2,
            totalWastedSpace: 200,
            scanDurationMs: 0,
            groups: [
                FfiDuplicateGroup(paths: ["/a", "/b"], fileCount: 2, fileSize: 50, bestPath: "/a"),
                FfiDuplicateGroup(paths: ["/c", "/d"], fileCount: 2, fileSize: 100, bestPath: "/c"),
            ]
        )

        let table = vm.exportTable()
        XCTAssertEqual(table.rows.count, 4)
        XCTAssertEqual(table.rows.map { $0[0] }, ["1", "1", "2", "2"], "group index increments per group")
        XCTAssertEqual(table.rows[3], ["2", "d", "Documents", "100", "no"])
    }

    @MainActor
    func testLargeOldFilesExportTable_rowPerFile() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = FfiLargeFileScanResult(
            files: [FfiLargeFile(fixturePath: "/x", size: 999, ageDays: 30)],
            totalSize: 999
        )

        let table = vm.exportTable()
        XCTAssertEqual(table.headers, ["Name", "Location", "Size (bytes)", "Age (days)"])
        XCTAssertEqual(table.rows, [["x", "Selected Folder", "999", "30"]])
    }

    @MainActor
    func testDownloadsExportTable_rowPerItem() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        vm.scanResult = FfiSelectedDownloadsReview(
            items: [FfiDownloadReviewItem(
                candidateId: String(repeating: "a", count: 48),
                displayName: "installer.dmg",
                locationLabel: "Selected Folder",
                size: 5,
                category: .installer,
                ageDays: 10,
                defaultSelected: false
            )],
            totalSize: 5,
            scannedCount: 1,
            skippedCount: 0,
            terminal: .completed,
            issueReasons: [],
            cleanupAvailable: true
        )

        let table = vm.exportTable()
        XCTAssertEqual(table.headers, ["Name", "Location", "Category", "Size (bytes)", "Age (days)"])
        XCTAssertEqual(table.rows, [["installer.dmg", "Selected Folder", "Installers", "5", "10"]])
    }

    @MainActor
    func testExportTable_emptyResult_hasNoRows() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        XCTAssertTrue(vm.exportTable().isEmpty)
    }
}

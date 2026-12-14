import XCTest

@testable import EmeraldCore

/// Version-comparison contract for the hand-rolled update check.
final class UpdateCheckerTests: XCTestCase {

    func testPatchMinorMajorOrdering() {
        XCTAssertTrue(UpdateChecker.isNewer("1.0.1", than: "1.0.0"))
        XCTAssertTrue(UpdateChecker.isNewer("1.1.0", than: "1.0.9"))
        XCTAssertTrue(UpdateChecker.isNewer("2.0.0", than: "1.9.9"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.0", than: "1.0.1"))
    }

    func testNumericNotLexicographic() {
        // "1.10.0" > "1.9.9" numerically (lexicographic would say otherwise).
        XCTAssertTrue(UpdateChecker.isNewer("1.10.0", than: "1.9.9"))
        XCTAssertFalse(UpdateChecker.isNewer("1.9.9", than: "1.10.0"))
    }

    func testEqualVersionsAreNotNewer() {
        XCTAssertFalse(UpdateChecker.isNewer("1.2.3", than: "1.2.3"))
    }

    func testShorterFormsPadWithZeros() {
        XCTAssertFalse(UpdateChecker.isNewer("1.2", than: "1.2.0"))
        XCTAssertTrue(UpdateChecker.isNewer("1.2.1", than: "1.2"))
    }

    func testSuffixesReadLeadingDigits() {
        XCTAssertTrue(UpdateChecker.isNewer("1.3.0-beta", than: "1.2.9"))
        XCTAssertFalse(UpdateChecker.isNewer("1.2.0-rc1", than: "1.2.0"))
    }

    func testLanguageOverrideWrites() {
        let defaults = UserDefaults(suiteName: "test.appLanguage")!
        defaults.removePersistentDomain(forName: "test.appLanguage")

        AppLanguage.korean.apply(to: defaults)
        XCTAssertEqual(defaults.array(forKey: "AppleLanguages") as? [String], ["ko"])

        AppLanguage.english.apply(to: defaults)
        XCTAssertEqual(defaults.array(forKey: "AppleLanguages") as? [String], ["en"])

        AppLanguage.system.apply(to: defaults)
        // Removal restores inheritance from the global domain (that IS
        // "system default") — assert the suite-level override is gone,
        // not the resolved value.
        XCTAssertNil(defaults.persistentDomain(forName: "test.appLanguage")?["AppleLanguages"])

        defaults.removePersistentDomain(forName: "test.appLanguage")
    }
}

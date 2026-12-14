import SwiftUI
import XCTest

@testable import EmeraldCore

/// G1 motion-foundation components (docs/design-direction.md §4).
/// Pure logic only — visual behavior is covered by previews and the
/// snapshot pass planned in G5.

// MARK: - Stagger

final class StaggerDelayTests: XCTestCase {
    func testFirstItemHasNoDelay() {
        XCTAssertEqual(Stagger.delay(index: 0), 0)
    }

    func testDelayGrowsLinearlyWithIndex() {
        XCTAssertEqual(Stagger.delay(index: 3, base: 0.05), 0.15, accuracy: 0.0001)
        XCTAssertLessThan(Stagger.delay(index: 2), Stagger.delay(index: 5))
    }

    func testDelayIsCapped() {
        XCTAssertEqual(Stagger.delay(index: 500, base: 0.05, cap: 0.6), 0.6)
    }

    func testNegativeIndexClampsToZero() {
        XCTAssertEqual(Stagger.delay(index: -4), 0)
    }
}

// MARK: - SparkleBurst

final class SparkleBurstTests: XCTestCase {
    func testParticleGenerationIsDeterministic() {
        let a = SparkleBurst.makeParticles(count: 26, seed: 42)
        let b = SparkleBurst.makeParticles(count: 26, seed: 42)
        XCTAssertEqual(a, b, "Same seed must produce the same burst")
    }

    func testDifferentSeedsProduceDifferentBursts() {
        let a = SparkleBurst.makeParticles(count: 26, seed: 1)
        let b = SparkleBurst.makeParticles(count: 26, seed: 2)
        XCTAssertNotEqual(a, b)
    }

    func testParticlePropertiesStayInDesignedRanges() {
        for particle in SparkleBurst.makeParticles(count: 64, seed: 7) {
            XCTAssertTrue((0.4...1.0).contains(particle.speed))
            XCTAssertTrue((3.0...7.0).contains(particle.size))
            XCTAssertTrue((0.6...1.0).contains(particle.brightness))
            XCTAssertTrue((-1.6...1.6).contains(particle.spin))
        }
    }

    func testCountIsRespectedAndNegativeIsEmpty() {
        XCTAssertEqual(SparkleBurst.makeParticles(count: 12, seed: 9).count, 12)
        XCTAssertTrue(SparkleBurst.makeParticles(count: -3, seed: 9).isEmpty)
    }

    func testEaseOutCurveShape() {
        XCTAssertEqual(SparkleBurst.easeOut(0), 0, accuracy: 0.0001)
        XCTAssertEqual(SparkleBurst.easeOut(1), 1, accuracy: 0.0001)
        // Decelerating: first half covers more than half the distance.
        XCTAssertGreaterThan(SparkleBurst.easeOut(0.5), 0.5)
        // Clamped outside 0...1.
        XCTAssertEqual(SparkleBurst.easeOut(-1), 0)
        XCTAssertEqual(SparkleBurst.easeOut(2), 1)
    }

    func testSplitMix64IsDeterministicAndNonRepeating() {
        var a = SplitMix64(state: 123)
        var b = SplitMix64(state: 123)
        let seqA = (0..<8).map { _ in a.next() }
        let seqB = (0..<8).map { _ in b.next() }
        XCTAssertEqual(seqA, seqB)
        XCTAssertEqual(Set(seqA).count, seqA.count, "No trivial cycles in 8 draws")
    }
}

// MARK: - CrystalGeometry

final class CrystalGeometryTests: XCTestCase {
    func testAllPointsAreNormalized() {
        let all = CrystalGeometry.outline + CrystalGeometry.facets.flatMap(\.points)
        for point in all {
            XCTAssertTrue((0.0...1.0).contains(point.x), "x out of range: \(point)")
            XCTAssertTrue((0.0...1.0).contains(point.y), "y out of range: \(point)")
        }
    }

    func testFacetStructureMatchesIcon() {
        XCTAssertEqual(CrystalGeometry.facets.count, 8, "8 facets mirror generate_icon.py")
        for facet in CrystalGeometry.facets {
            XCTAssertGreaterThanOrEqual(facet.points.count, 3, "Facets are polygons")
        }
        XCTAssertEqual(CrystalGeometry.outline.count, 8)
    }

    func testEveryToneIsUsed() {
        let used = Set(CrystalGeometry.facets.map { "\($0.tone)" })
        XCTAssertEqual(used.count, CrystalGeometry.Tone.allCases.count,
                       "Light split should exercise all five tones")
    }

    func testShapePathStaysInsideRect() {
        let rect = CGRect(x: 0, y: 0, width: 100, height: 100)
        let path = CrystalShape(points: CrystalGeometry.outline).path(in: rect)
        XCTAssertFalse(path.isEmpty)
        let bounds = path.boundingRect
        XCTAssertTrue(rect.insetBy(dx: -0.001, dy: -0.001).contains(bounds))
    }
}

// MARK: - AnimatedNumber

final class AnimatedNumberTests: XCTestCase {
    func testAnimatableDataDrivesValue() {
        var view = AnimatedNumberText(value: 0) { "\(Int($0))" }
        view.animatableData = 42
        XCTAssertEqual(view.value, 42)
        XCTAssertEqual(view.animatableData, 42)
    }

    func testBytesFactoryFormatsLikeSharedFormatter() {
        let mb: UInt64 = 5_300_000
        let text = CountUpText.bytes(mb)
        XCTAssertEqual(text.formatter(Double(mb)), mb.formattedBytes)
        XCTAssertEqual(text.value, Double(mb))
    }

    func testIntegerFactoryRoundsIntermediateValues() {
        let text = CountUpText.integer(7)
        XCTAssertEqual(text.formatter(3.4), "3")
        XCTAssertEqual(text.formatter(3.6), "4")
        XCTAssertEqual(text.formatter(7.0), "7")
    }

    func testBytesFactoryClampsNegativeInterpolation() {
        // Spring overshoot below zero must not crash the UInt64 conversion.
        let text = CountUpText.bytes(10)
        XCTAssertEqual(text.formatter(-3.0), UInt64(0).formattedBytes)
    }
}

// MARK: - SparkleBurst crystal shards

final class SparkleShardTests: XCTestCase {
    func testShardPathFitsWithinSide() {
        let path = SparkleBurst.shardPath(side: 10)
        let box = path.boundingRect
        XCTAssertFalse(path.isEmpty)
        XCTAssertLessThanOrEqual(box.width, 10.001)
        XCTAssertLessThanOrEqual(box.height, 10.001)
        // Centered on the origin: the box must straddle both axes.
        XCTAssertLessThan(box.minX, 0)
        XCTAssertGreaterThan(box.maxX, 0)
        XCTAssertLessThan(box.minY, 0)
        XCTAssertGreaterThan(box.maxY, 0)
    }

    func testShardPathScalesLinearly() {
        let small = SparkleBurst.shardPath(side: 4).boundingRect
        let large = SparkleBurst.shardPath(side: 8).boundingRect
        XCTAssertEqual(large.width / small.width, 2.0, accuracy: 0.01)
    }
}

// MARK: - ScanHero (M1)

final class ScanHeroMathTests: XCTestCase {
    /// Concrete Center type just to reach the static math helpers.
    private typealias Hero = ScanHero<EmptyView>

    func testAngleWrapsWithinFullTurn() {
        for t in [0.0, 1.5, 6.0, 6.1, 599.9] {
            let a = Hero.angle(at: t, period: 6)
            XCTAssertGreaterThanOrEqual(a, 0, "t=\(t)")
            XCTAssertLessThan(a, 2 * .pi, "t=\(t)")
        }
        // One full period returns to the start.
        XCTAssertEqual(Hero.angle(at: 6.0, period: 6), Hero.angle(at: 0, period: 6), accuracy: 1e-9)
        // Quarter period = quarter turn.
        XCTAssertEqual(Hero.angle(at: 1.5, period: 6), .pi / 2, accuracy: 1e-9)
    }

    func testNegativePeriodCounterRotates() {
        let forward = Hero.angle(at: 1.0, period: 8)
        let backward = Hero.angle(at: 1.0, period: -8)
        // Same instant, mirrored phase: they sum to a full turn.
        XCTAssertEqual(forward + backward, 2 * .pi, accuracy: 1e-9)
        XCTAssertNotEqual(forward, backward)
    }

    func testZeroPeriodIsStationary() {
        XCTAssertEqual(Hero.angle(at: 123.4, period: 0), 0)
    }

    func testOrbitPositionStaysOnCircle() {
        let center = CGPoint(x: 84, y: 84)
        for angle in stride(from: 0.0, to: 2 * .pi, by: .pi / 7) {
            let p = Hero.orbitPosition(center: center, radius: 80, angle: angle)
            let distance = hypot(p.x - center.x, p.y - center.y)
            XCTAssertEqual(distance, 80, accuracy: 1e-9, "angle=\(angle)")
        }
    }

    func testOrbitPositionCardinalPoints() {
        let center = CGPoint.zero
        let right = Hero.orbitPosition(center: center, radius: 10, angle: 0)
        XCTAssertEqual(right.x, 10, accuracy: 1e-9)
        XCTAssertEqual(right.y, 0, accuracy: 1e-9)
        let down = Hero.orbitPosition(center: center, radius: 10, angle: .pi / 2)
        XCTAssertEqual(down.x, 0, accuracy: 1e-9)
        XCTAssertEqual(down.y, 10, accuracy: 1e-9)
    }
}

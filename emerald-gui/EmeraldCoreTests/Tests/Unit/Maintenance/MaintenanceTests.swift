import SwiftUI
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

final class MaintenanceFlowStateTests: XCTestCase {
    func testAllFourStatesAreDistinct() {
        let states: [MaintenanceViewModel.FlowState] = [.idle, .running, .completed, .error]
        for i in states.indices {
            for j in states.indices where j > i {
                XCTAssertNotEqual(states[i], states[j])
            }
        }
    }
}

final class MaintenanceTaskModelTests: XCTestCase {
    func testCommercialCatalogueIsExactlyTheTwoTypedV1Tasks() {
        XCTAssertEqual(MaintenanceView.allTasks.count, 2)
        XCTAssertEqual(MaintenanceView.v1Tasks, MaintenanceView.allTasks)
        XCTAssertEqual(
            Set(MaintenanceView.allTasks.map(\.performanceTask)),
            [.freeUpMemory, .flushDnsCache]
        )
    }

    func testTaskIdsTitlesAndTypedIdentitiesAreUnique() {
        let tasks = MaintenanceView.allTasks
        XCTAssertEqual(Set(tasks.map(\.id)).count, tasks.count)
        XCTAssertEqual(Set(tasks.map(\.title)).count, tasks.count)
        XCTAssertEqual(Set(tasks.map(\.performanceTask)).count, tasks.count)
    }

    func testEveryTaskHasDisplayMetadata() {
        for task in MaintenanceView.allTasks {
            XCTAssertFalse(task.id.isEmpty)
            XCTAssertFalse(task.title.isEmpty)
            XCTAssertFalse(task.description.isEmpty)
            XCTAssertFalse(task.icon.isEmpty)
        }
    }

    func testTypedTaskMapping() {
        XCTAssertEqual(MaintenanceView.taskById("free-up-ram")?.performanceTask, .freeUpMemory)
        XCTAssertEqual(MaintenanceView.taskById("flush-dns-cache")?.performanceTask, .flushDnsCache)
        XCTAssertNil(MaintenanceView.taskById("daily-maintenance"))
        XCTAssertNil(MaintenanceView.taskById(""))
    }

    func testBothV1TasksRequireTheAuthenticatedHelper() {
        XCTAssertEqual(MaintenanceView.adminTaskCount, 2)
        XCTAssertTrue(MaintenanceView.allTasks.allSatisfy(\.requiresAdmin))
    }

    func testCatalogueOrderingIsDeterministic() {
        XCTAssertEqual(MaintenanceView.allTasks.map(\.id), ["free-up-ram", "flush-dns-cache"])
    }

    func testTaskEqualityAndHashingUseStableId() {
        XCTAssertNotEqual(MaintenanceView.allTasks[0], MaintenanceView.allTasks[1])
        XCTAssertEqual(Set(MaintenanceView.allTasks).count, 2)
    }
}

final class MaintenanceTaskCategoryTests: XCTestCase {
    func testCategoryMetadataRemainsTotal() {
        XCTAssertEqual(MaintenanceTask.Category.allCases.count, 5)
        for category in MaintenanceTask.Category.allCases {
            XCTAssertFalse(category.rawValue.isEmpty)
            XCTAssertFalse(category.displayName.isEmpty)
            XCTAssertFalse(category.icon.isEmpty)
        }
    }

    func testShippedCategoryDistribution() {
        XCTAssertEqual(MaintenanceView.tasks(for: .memory).count, 1)
        XCTAssertEqual(MaintenanceView.tasks(for: .network).count, 1)
        XCTAssertTrue(MaintenanceView.tasks(for: .routine).isEmpty)
        XCTAssertTrue(MaintenanceView.tasks(for: .index).isEmpty)
        XCTAssertTrue(MaintenanceView.tasks(for: .disk).isEmpty)
    }
}

final class MaintenanceTaskSelectionTests: XCTestCase {
    func testSelectAndDeselectExactCatalogue() {
        let allIds = Set(MaintenanceView.allTasks.map(\.id))
        XCTAssertEqual(allIds, ["free-up-ram", "flush-dns-cache"])
        var selected = Set<String>()
        selected.formUnion(allIds)
        XCTAssertEqual(selected, allIds)
        selected.subtract(allIds)
        XCTAssertTrue(selected.isEmpty)
    }
}

final class MaintenanceViewRoutingTests: XCTestCase {
    func testMaintenanceLivesInSpeedGroup() {
        XCTAssertEqual(SidebarSection.maintenance.rawValue, "Maintenance")
        XCTAssertEqual(SidebarSection.maintenance.group, .speed)
        XCTAssertTrue(SidebarGroup.speed.items.contains(.maintenance))
    }
}

final class MaintenanceThemeIntegrationTests: XCTestCase {
    func testStatusColorsExist() {
        XCTAssertNotNil(Theme.success)
        XCTAssertNotNil(Theme.warning)
        XCTAssertNotNil(Theme.danger)
    }
}

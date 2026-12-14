enum StorageFixtureLayoutStrategy: Equatable {
    case switchable
    case simultaneous

    static func resolve(
        hasMapSwitch: Bool,
        hasListSwitch: Bool
    ) -> StorageFixtureLayoutStrategy? {
        switch (hasMapSwitch, hasListSwitch) {
        case (true, true): .switchable
        case (false, false): .simultaneous
        case (true, false), (false, true): nil
        }
    }
}

// swift-tools-version: 5.9

import PackageDescription

let package = Package(
    name: "EmeraldRustFFI",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .library(
            name: "EmeraldRustFFI",
            targets: ["EmeraldRustFFI"]
        ),
    ],
    targets: [
        .target(
            name: "EmeraldRustFFI",
            dependencies: ["emerald_coreFFI"],
            path: "Sources/EmeraldRustFFI"
        ),
        .systemLibrary(
            name: "emerald_coreFFI",
            path: "include",
            pkgConfig: nil,
            providers: nil
        ),
    ]
)

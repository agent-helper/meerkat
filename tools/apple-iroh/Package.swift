// swift-tools-version: 6.1
import PackageDescription

// Deliberately local-only: a missing artifact is a build error, never a fallback
// to an official binary whose ABI lacks Meerkat's pinned extensions.
let package = Package(
    name: "MeerkatIroh",
    platforms: [.iOS("17.5"), .macOS(.v14)],
    products: [.library(name: "MeerkatIroh", targets: ["MeerkatIroh"])],
    targets: [
        .binaryTarget(name: "Iroh", path: "Artifacts/Iroh.xcframework"),
        .target(name: "MeerkatIroh", dependencies: ["Iroh"],
                path: "Artifacts/Swift/MeerkatIroh",
                // UniFFI 0.31.2's generated async callback bridge uses Swift 5,
                // matching the pinned upstream package's language mode.
                swiftSettings: [.swiftLanguageMode(.v5)],
                linkerSettings: [
                    .linkedFramework("Network"),
                    .linkedFramework("SystemConfiguration"),
                    .linkedLibrary("resolv"),
                    .linkedFramework("CoreWLAN", .when(platforms: [.macOS])),
                ]),
        .testTarget(name: "MeerkatIrohTests", dependencies: ["MeerkatIroh"], path: "Tests/Swift"),
    ]
)

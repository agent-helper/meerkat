// swift-tools-version: 6.1
import PackageDescription

let package = Package(
    name: "MeerkatKit",
    platforms: [.iOS("18.0"), .macOS(.v14)],
    products: [
        .library(name: "MeerkatKit", targets: ["MeerkatKit"]),
    ],
    dependencies: [
        .package(path: "../../tools/apple-iroh"),
        .package(url: "https://github.com/apple/swift-protobuf.git", exact: "1.43.0", traits: []),
    ],
    targets: [
        .target(name: "MeerkatKit", dependencies: [
            .product(name: "MeerkatIroh", package: "apple-iroh"),
            .product(name: "SwiftProtobuf", package: "swift-protobuf"),
        ]),
        .testTarget(name: "MeerkatKitTests", dependencies: ["MeerkatKit", .product(name: "MeerkatIroh", package: "apple-iroh")]),
    ]
)

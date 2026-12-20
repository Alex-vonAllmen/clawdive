// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "ClawDiveApp",
    platforms: [.macOS(.v14)],
    targets: [
        // Everything that can be reasoned about without a window: the engine
        // connection, message decoding, screen capture and input.
        .target(name: "ClawDiveKit"),
        // The menu-bar app.
        .executableTarget(name: "ClawDive", dependencies: ["ClawDiveKit"]),
        .testTarget(name: "ClawDiveKitTests", dependencies: ["ClawDiveKit"]),
    ]
)

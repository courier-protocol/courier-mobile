// swift-tools-version: 6.0
// Run scripts/build-apple.sh first. It writes the library and the generated Swift file to
// build/apple.
import PackageDescription

// The library of the test kit contains the core, and a program can link only one Rust library.
// scripts/test-apple.sh sets this variable. An app never needs it.
let testing = Context.environment["COURIER_MOBILE_TESTING"] == "1"

let package = Package(
    name: "courier-mobile",
    platforms: [.iOS(.v16), .macOS(.v13)],
    products: [
        .library(
            name: "CourierMobile",
            targets: testing ? ["CourierMobile", "CourierMobileSimulation"] : ["CourierMobile"])
    ],
    targets: [
        .binaryTarget(
            name: "CourierMobileLibrary",
            path: testing
                ? "build/apple/CourierMobileTestKit.xcframework"
                : "build/apple/CourierMobileCore.xcframework"),
        .target(
            name: "CourierMobileCore",
            dependencies: ["CourierMobileLibrary"],
            path: "build/apple/swift/CourierMobileCore"),
        .target(
            name: "CourierMobile",
            dependencies: ["CourierMobileCore"],
            path: "apple/Sources/CourierMobile",
            resources: [.copy("PrivacyInfo.xcprivacy")]),
    ])

if testing {
    package.targets += [
        .target(
            name: "CourierMobileTestKit",
            dependencies: ["CourierMobileCore"],
            path: "build/apple/swift/CourierMobileTestKit",
            linkerSettings: [.linkedFramework("Security"), .linkedFramework("CoreFoundation")]),
        // The phone, the device and the server of the tests, also for the tests of an app.
        .target(
            name: "CourierMobileSimulation",
            dependencies: ["CourierMobile", "CourierMobileTestKit"],
            path: "apple/Simulation"),
        .testTarget(
            name: "CourierMobileTests",
            dependencies: ["CourierMobile", "CourierMobileSimulation"],
            path: "apple/Tests/CourierMobileTests"),
    ]
}

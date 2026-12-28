// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "CourierExample",
    platforms: [.iOS(.v16)],
    dependencies: [.package(name: "courier-mobile", path: "../..")],
    targets: [
        .executableTarget(
            name: "CourierExample",
            dependencies: [.product(name: "CourierMobile", package: "courier-mobile")],
            // Not a setting for xcodebuild: that one also applies to the library, and Xcode 26
            // suppresses the warnings of a dependency. test-apple.sh checks the library.
            swiftSettings: [.unsafeFlags(["-warnings-as-errors"])])
    ])

# Changelog

The version is the value `version` in `Cargo.toml`. It applies to the Rust core, the
Swift package and the Android library. Below 1.0 each version can change the
interfaces.

## 0.2.0

Alpha software. The library uses the core of version 0.2.0. The interfaces for Swift and
Kotlin are the same as in 0.1.0. A gateway of this version works with devices and servers
of 0.1.0.

Known limits: the limits of 0.1.0 still apply.

## 0.1.0

First release. Alpha software.

Content:

- Swift package `CourierMobile` for iOS 16 and macOS 13 or later, with the core as an
  XCFramework
- Android library `io.github.courier-protocol:courier-mobile` for Android 10 or later,
  as a Maven repository in a directory
- Test kit with a simulated device and a simulated server

Known limits:

- The iOS part ran on one iPhone 14 Pro.
- The Android part never ran on a phone.
- The files are not signed with a certificate of Apple or Google. The attestation of
  GitHub shows that the workflow of this repository built them.

# Contributing

The library is experimental. Open an issue before a large change.

## Rules

- Protocol logic belongs to the Courier repository, not here. Swift and Kotlin
  code contains no Courier UUID, path or CBOR.
- A gateway holds no keys of devices. The core must not depend on the security
  layer.
- Rust has the lints of the Courier repository. `unsafe` is forbidden.
- Do not let a panic cross the language border.
- All calls into the core come from one queue.
- A new dependency needs a reason in the manifest or in the design.
- A change of the interface of the core needs `docs/design.md`, Section 3, and
  `scripts/generate-bindings.sh --update` in the same commit.
- Say what you did not test. Do not claim that something works on a phone
  unless it ran on a phone.
- Write short, plain English.

## Checks

| Command | Needs | Content |
|---------|-------|---------|
| `scripts/check.sh` | Rust. On macOS also Xcode | Format, clippy, Rust tests, dependency check, interface, bindings |
| `scripts/test-apple.sh` | Xcode with an iOS simulator | Swift tests on macOS and in the simulator, example app |
| `scripts/check-android.sh` | JDK 17 or later, Gradle 9.1 or later | Tests on a Java virtual machine, type check |

`.github/workflows/ci.yml` runs them. It takes the Courier repository from
<https://github.com/courier-protocol/courier> at a fixed commit. Change the commit
in the workflow when the library needs a newer core. The workflow never ran.

## License

Contributions are under Apache-2.0.

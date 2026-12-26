# Tests of the Android directory

## On a computer without an Android SDK

Needs cargo, a JDK 17 or later and Gradle 9.1 or later. The repository has no
Gradle wrapper, because it holds no binary files.

```sh
JAVA_HOME=<jdk> GRADLE=<gradle 9.1> scripts/check-android.sh
```

The first run downloads the dependencies, with a framework jar of about
200 MB.

| Part | It proves | It does not prove |
|------|-----------|-------------------|
| `:adapter:test`, `GatewayTest` | A message goes from the simulated device through `CourierGateway`, the core and the server of the test kit and back, also over HTTPS. A new process sends a stored uplink. A damaged file switches the gateway off. `deliverStored` works with a simulated clock jump. No ACK, no connection and no request after a failed write of the file | Anything about Bluetooth or Android |
| `:adapter:test`, `TransportTest` | TLS 1.3 only, check of name and certificate authority, address filter, no redirect, size limit, limit of the received bytes below TLS, no extra headers, on the JVM | The TLS stack and the trust store of Android |
| `:adapter:test`, `LinksTest`, `ScanScheduleTest`, `PhoneRulesTest`, `BluetoothStateTest` | The order of the GATT steps and the writes, the limits for scan starts, the network state, the foreground state, the state file | That Android behaves as these classes assume |
| `:stubcheck:compileKotlin` | The Android classes and the sample app compile without warnings against `android-all` | The build with the SDK, lint, the behaviour |

## On a computer with an Android SDK and NDK

Not run by the author. Set `ANDROID_HOME` and `ANDROID_NDK_HOME`.

1. Build the core for the phone. This proves that the core and its
   dependencies build for Android.

   ```sh
   rustup target add aarch64-linux-android x86_64-linux-android
   scripts/build-android.sh
   ```

2. Build the library and run lint. This proves that the sources, the manifest
   and the Gradle files are correct.

   ```sh
   cd android
   gradle :courier-mobile:assembleRelease :courier-mobile:lintRelease
   ```

3. Run the JVM tests again. They do not use the SDK.

   ```sh
   gradle :adapter:test
   ```

4. Add the library to an app with R8 on. Start the app and call
   `gateway.status`. This proves that the library loads through JNA and that
   the R8 rules are sufficient. An x86_64 emulator is sufficient for this
   step.

## On a phone, with a Courier device

Nothing below was done.

| Step | It proves |
|------|-----------|
| Enable the gateway near a device with a stored message | Scan filter, GATT steps, MTU, notifications, writes and the whole path |
| An app without `neverForLocation` and without the location permission | The status `BluetoothNotDeclared` |
| Remove a permission, switch Bluetooth off and on | The status follows, and the gateway starts again |
| Change between Wi-Fi and mobile data | The network state, and new connections after the change |
| Rotate the screen, then leave the app | The foreground state |
| Foreground service and screen off, phones of three vendors | The points 10 to 12 of `docs/design.md`, Section 9.5 |

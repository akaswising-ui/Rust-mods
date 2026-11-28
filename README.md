# Rust-mods: Android Java Mod Mode

This repository is an Android integration workbench for Horizon Java Bridge. It is not yet a complete Android game build.

## Included

- `android-jvm-loader/`: Rust runtime discovery for Android OpenJDK 25, ABI checks, and an Android-only `dlopen` / `JNI_CreateJavaVM` loader.
- `docs/android-integration.md`: integration requirements for the Horizon/Starling host.
- `.github/workflows/android-check.yml`: host tests and an Android ARM64 cross-target check.

## Architecture

The existing Horizon Java Bridge keeps the game, world, networking and renderer in Rust, while an embedded JVM runs Fabric mod code. This repository adds the missing Android runtime-loading layer. The Android runtime is not bundled; the app must provision a Java 25 Android runtime in app-private storage.

An Android runtime is not interchangeable with a desktop JRE. Do not copy a desktop `libjvm.so` into the APK.

## Local checks

```sh
cd android-jvm-loader
cargo test
cargo check --target aarch64-linux-android
```

## Status

- [x] Java 25 runtime layout discovery
- [x] Pojav/FCL-style Android JRE path detection
- [x] Android ABI validation
- [x] Android JNI invocation loader source
- [x] Host-side unit tests
- [ ] Integrate into upstream `horizon-jvm::create_vm`
- [ ] Android Java 25 runtime provisioning in the Starling launcher
- [ ] Combined Android game build
- [ ] Real-device Fabric mod testing

Cross-compilation is not proof of in-game compatibility.
# Android integration plan for Horizon Java Bridge

## Existing bridge contract

The upstream bridge starts HotSpot once per game process, finds the Java home, loads `libjvm`, resolves `JNI_CreateJavaVM`, and boots Fabric Loader with the player's Java 26.3 jars. Rust owns the world, ticking, multiplayer, saving and rendering; the JVM runs mod code and reports changes back through the bridge.

The current upstream `horizon-jvm` crate uses `libloading::Library::new(&libjvm_path)`; its published beta launcher targets Linux and Windows. Android needs more than adding an Android Rust target.

## Runtime source

Use an Android-built OpenJDK 25 runtime, not a desktop JRE. FCL-Team's Android OpenJDK build has a `Build_JRE_25` branch for Android and documents NDK r28. Start with `arm64-v8a`; add Android x86_64 only after device tests. The JVM runtime is a dependency and does not belong inside a content `.hmod`.

Provision the runtime in app-private storage, for example:

```text
<app-files>/java-mods/runtime-25/
  release
  lib/modules
  lib/server/libjvm.so
  ... native .so dependencies
```

Some Android JRE packages use `jre/lib/aarch64/server/libjvm.so`; the loader accepts both layouts. The host app must pass the runtime's absolute home directory to the bridge.

## Rust bridge changes required

1. Add an Android-specific loader in `crates/horizon-jvm` and call it from `create_vm` instead of desktop `libloading::Library::new` on Android.
2. Resolve `libjvm.so` in both JDK and Pojav/FCL Android layouts. `android-jvm-loader` implements this validation.
3. Before `JNI_CreateJavaVM`, preload runtime dependencies with `dlopen(RTLD_NOW | RTLD_GLOBAL)`. Android's linker and library namespaces differ from desktop `LD_LIBRARY_PATH`; do not assume setting an environment variable is enough.
4. Keep every `dlopen` handle alive for the whole game process. HotSpot must not be unloaded after VM creation.
5. Use app-private absolute paths, verify Java 25, and report missing libraries by exact path.
6. Start the JVM only when the player enables Java Mod Mode and at least one `.jar` exists. With the mode off, the Rust game must start without loading Java.
7. Apply an Android heap cap. The JVM and Rust game share process memory; do not reuse desktop heap defaults without measuring total RAM and native allocations.
8. Build `horizon-jvm` and the Android Starling client together. The helper crate alone is not a playable game integration.

## Android UI behaviour

Expose an opt-in **Java Mod Mode** switch beside the instance's Play action. When enabled, show:

- Runtime state: missing / verifying / Java 25 ready / incompatible ABI.
- A `mods-java/` folder with add/remove controls for `.jar` files.
- A first-use warning about added download size, RAM use and battery use.
- Fabric load reports, including entrypoint and mixin failures.
- A safe fallback: disable Java Mod Mode and launch the unmodified Rust game if the bridge fails.

## Acceptance tests

1. No JRE and mode off: the game starts normally and loads no JVM.
2. Mode on with no JRE: show a clear runtime-required message, without a crash loop.
3. Java 21: reject before `dlopen`, because the bridge targets Java 25.
4. Java 25 on arm64-v8a: `JNI_CreateJavaVM` succeeds and `Runtime.version()` reports 25.
5. Load a test Fabric mod with a server tick callback and verify its expected tick cadence.
6. Verify a Fabric mixin changes one deterministic game value visible in Rust's world state.
7. Disable mode and restart: no JVM is created.
8. Repeat on a physical Android ARM64 device; CI and emulator checks do not substitute for this.

## Scope limits

This does not make every Fabric, Forge or NeoForge mod compatible. The existing beta is Fabric 26.3; Forge and NeoForge need separate loader work. Renderer replacements such as Sodium/Iris are not useful in a game with its own renderer. Android memory, graphics and input constraints need mod-by-mod testing.
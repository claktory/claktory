# Claktory on Android: the native host

The Android app is the same Flutter app the iPhone runs, in a thin Kotlin
host, talking to the person's Claktory through the same Rust tunnel. This
file is the host's design: the build tuple, the host's shape, how the
tunnel library gets built and packaged, the JNI bootstrap iroh needs, and
the gate every release artifact passes. The work and its reasons are in
Iris's spec (`workspace/factory-research/android.md`, Part I §3–4, §8;
Part II A); this is how the Android Native side carries it out.

Status: **A.1 boot proof done on the emulator** (§7, "Results"); device
acceptance still owed. Later packages are still design.

Owner: Raj (Android Native). Shared files named below stay their owners';
the changes they need are handed over as reviewed diffs.

## 1. The build tuple

`toolchain.properties` pins every tool, and is the one place they're
named: Gradle reads it for SDK levels, ABIs and the NDK; the scripts
(`scripts/android/`, Arjun's) check the machine against it before building
and record it beside every artifact; the verifier reads its ABIs, page
size and minSdk.

| Pin | Value | Why |
|---|---|---|
| Flutter / Dart | 3.50.0 (ab2912035e) / 3.14.0 | What `app/.metadata` and the iPhone and Mac builds use. |
| Rust | 1.97.1, targets `aarch64-linux-android`, `x86_64-linux-android` | `rust-toolchain.toml`'s channel; the targets are a handoff (§3). |
| JDK | Temurin 21 LTS, explicit path | AGP 9.3 needs ≥17; Gradle 9.5 runs on 17–26. One named JDK, never an IDE's bundled one or whatever `JAVA_HOME` holds. |
| Gradle | 9.5.0, distribution SHA-256 pinned | Flutter 3.50's template; `distributionSha256Sum` in the wrapper so a swapped download fails. |
| AGP | **9.3.3** (template says 9.3.1) | Same minor as Flutter's template, patch fixes only; inside Flutter 3.50's known-supported range (≤9.4). 9.4.x is a later, deliberate upgrade. |
| Kotlin | 2.4.20 | Flutter's template and its max known KGP. AGP 9 compiles Kotlin itself. |
| minSdk / compile / target | 24 / 36 / 36 | 24 is Flutter's floor and the NDK API the Rust and C code link for (Flutter hands minSdk to the native-assets hook, `targetNdkApi`). 36 is Play's requirement for new apps and updates. |
| Build tools | 36.0.0 | AGP 9.3's pairing. |
| NDK | 28.2.13676358 (r28c) | Flutter's template and AGP 9.3's default. r28+ links 16 KiB-aligned by default, and `native_toolchain_rust` needs ≥ r27 (it looks for the API-35 clang wrappers). |
| ABIs | `arm64-v8a`, `x86_64` | Phones are arm64; x86_64 is for emulators and CI hosts that aren't Apple silicon, and ChromeOS. No 32-bit ARM: untested support is worse than none (spec §3). Built with x86_64 only on prime ("Where builds run"). |
| Page size | 16 KiB | Required of apps targeting 35+; built that way from day one. |
| bundletool | 1.18.3 | Current release (Google Maven), for AAB config dumps and APK sets. |

**The build never installs anything itself.** `gradle.properties` sets
`android.builder.sdkDownload=false` (AGP otherwise installs a missing NDK or
platform on its own, licences and all) and turns off Gradle's JDK
auto-provisioning (`org.gradle.java.installations.auto-download=false`).
A missing piece fails the build and goes to Arjun. Gradle's and AGP's Maven
dependencies do download into `~/.gradle` on the first build, like Cargo's
crates: that cache is part of the install budget Matt approves.

**Every dependency is checked against its SHA-256.**
`gradle/verification-metadata.xml` lists the checksum of every artifact
the build resolves: Gradle's and AGP's tools, Flutter's engine and
embedding, plugins, ZXing and the test runners. Any mismatch, or an
artifact missing from the file, fails the build (Fugo's requirement for
store builds). Regenerate it whenever a dependency, AGP, Gradle or
Flutter changes, from a release configuration (so the registrant has no
dev-only plugins), and review the diff: it may only add or remove
components whose versions changed. If a version already in the file
gets a different checksum, don't commit it: stop and tell Fugo, since
that's the tampering the file exists to catch.

```sh
cd app && flutter build apk --config-only --release --flavor prod --target-platform android-arm64
cd android
P="-Pflutter.androidSdkRoot=$ANDROID_HOME -Pflutter.installedNdkVersions=28.2.13676358"
# Builds, tests and their tools, for the ABIs the app ships:
./gradlew --write-verification-metadata sha256 assembleProdRelease assembleProdProfile \
  assembleDevDebug testDevDebugUnitTest assembleDevDebugAndroidTest connectedDevDebugAndroidTest \
  -PclaktoryDebugSignedRelease=true $P -Ptarget-platform=android-arm64
```

(`connectedDevDebugAndroidTest` needs an emulator or phone; its test
runners are what it adds.) On this Mac that's arm64 only (Where builds
run, below): Gradle keeps the entries already in the file, so the x86_64
and 32-bit ARM engines recorded before stay; when Flutter's engine
changes, prime records the x86_64 one with
`-Ptarget-platform=android-arm64,android-x64`.

**Lint is a gate.** `tools/lint.sh` runs Android lint over the app and
its tests and fails on any error; run it before landing anything in
`app/android`. Every release build stops on its own on the two kinds
that got through before lint ran: a call minSdk 24 doesn't have
(`NewApi`: a launch crash on Android 7) and a receiver other apps can
reach (`UnspecifiedRegisterReceiverFlag`). Both are fatal in
`build.gradle.kts`, so the release's `lintVitalProdRelease` refuses them;
a planted API-26 call made it fail. A check lint can't follow (a helper
that tests the version) gets `@SuppressLint` with the reason beside it.

**Ambient overrides are refused, not tolerated.** The doctor script fails
when any of these are set: `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`,
`CARGO_BUILD_RUSTFLAGS`, `CARGO_TARGET_*_LINUX_ANDROID_RUSTFLAGS`,
`ANDROID_NDK_HOME`/`ANDROID_NDK_ROOT` pointing elsewhere than the pinned
NDK, or a `JAVA_HOME` that isn't the pinned JDK. Each of these silently
changes what gets built: the first three, for instance, switch off the
16 KiB link flag (§3).

### Where builds run

Nothing is built for x86 on an Apple-silicon Mac (Matt's rule, Bruno 48603
and 48619), and the app ships `x86_64` beside `arm64-v8a`. So:
- **On this Mac (Apple silicon):** arm64 only. Every build passes
  `--target-platform android-arm64` (Flutter) or `-Ptarget-platform=android-arm64`
  (Gradle): the dev and QA APKs, the device tests, lint. A build here whose
  target platforms include `android-x64` (given, or left out, which means
  all) stops at Flutter's compile step, before anything is compiled for it,
  with a sentence that says to build arm64 here and releases on prime.
  `-PclaktoryAbis=arm64-v8a` packages arm64 alone (the filter takes only
  ABIs from `android.abis`).
- **On prime** (the tailnet build machine Pericolo runs, as for the Linux
  x86_64 build): releases, with both ABIs. `tools/release_apk.sh` refuses
  on an Apple-silicon Mac and says to run it there.

## 2. The host

Generated once with `flutter create --platforms=android --org com.claktory`
in my checkout, then every generated file reviewed: anything it writes
outside `app/android/` is reverted, except `app/.metadata`'s new android
entry, which goes to its owner.

```
app/android/
  toolchain.properties  DESIGN.md  tools/          (this design, the verifier)
  settings.gradle.kts  build.gradle.kts  gradle.properties  .gitignore
  gradle/wrapper/gradle-wrapper.properties
  app/build.gradle.kts  app/proguard-rules.pro
  app/src/main/AndroidManifest.xml
  app/src/main/res/{mipmap-*,drawable*,values*,xml/{backup_rules,data_extraction_rules}.xml}
  app/src/main/kotlin/com/claktory/app/
    ClaktoryApplication.kt   the JNI bootstrap, first thing in the process (§4)
    TunnelBootstrap.kt       its one native method
    MainActivity.kt          thin: registers the adapters, nothing else
    Adapters.kt              which adapter answers which channel
    NetworkPath.kt           factory/network (boot proof, see below)
    DeviceChannel.kt …       factory/device, the stores (§5), and phase 2's
                             adapters (§10): AttachmentPicker, VoiceRecorder,
                             AudioPlayback, VideoPlayback, QrScanner, WebLinks
  app/src/test/…             JVM unit tests (Robolectric where Android is needed)
  app/src/androidTest/…      instrumentation tests, on an emulator or a phone
```

- **Ids.** `com.claktory.app`, and `com.claktory.app.dev` for Claktory Dev,
  as on the iPhone; `connectScheme` in `connectors.dart` already expects
  those. Product flavors `prod` and `dev`; the build script passes
  `--flavor dev` and `--dart-define=FACTORY_DEV=true` together, never one
  without the other. Kotlin package and namespace `com.claktory.app` for
  both.
- **MainActivity** is a `FlutterActivity` whose `configureFlutterEngine`
  calls `Adapters.register(engine, this)`; each adapter is its own class
  owning one channel, so a feature is a file, testable without the
  activity.
- **Manifest.** `INTERNET` and `ACCESS_NETWORK_STATE` (iroh's DNS reads the
  active network through `ConnectivityManager`; without the permission
  that throws). `allowBackup="false"`, `fullBackupContent` (≤ API 30) and
  `dataExtractionRules` (31+) excluding everything from cloud backup and
  device transfer. Camera as an optional feature, microphone asked on use,
  both later. Launcher activity `singleTop`, `adjustResize`, resizable, no
  orientation lock. `android:enableOnBackInvokedCallback="true"` (row 187):
  Back comes as the system's back callbacks. Opted out, Android sent the
  old onBackPressed, and an edge swipe pulled back and let go still went
  back. FlutterActivity registers its callback while the Dart has
  something to pop: from Android 14 it hands the Dart start, progress,
  cancel and commit, and only commit goes back; on 13 it's the commit
  alone. At the root, `MainActivity` registers its own callback before
  Flutter's (so Flutter's, when there, is always above it): the system's
  default there finishes a task not started from the launcher (a link, a
  share), tearing the engine down, so this one leaves through
  `popSystemNavigator`, as Home. The price is the system's back-to-home
  preview, which a registered callback turns off.
  Proof: `PredictiveBackTest` (instrumentation, on a full-size emulator:
  a 320×640 one behind a size override has the edge gesture off): the
  packaged manifest opts in (a Back key reaches a registered callback),
  and edge swipes injected as one touch are started then cancelled when
  pulled back to the edge, and invoked when let go (3 runs of 3 on API
  36); `RootBackTest`'s Back key at the root leaves the screen stopped.
  The screens' own handling is Doppio's driver; three-button Back stays
  in the foreground-core gate.
- **Release builds** shrink with R8; `proguard-rules.pro` keeps
  `TunnelBootstrap`'s native method. No debug-signing fallback: a release
  without its signing config fails.
- **factory/network belongs in the boot proof, not later parity.** iroh's
  network monitor on Android is a no-op (`netwatch` 0.20.2,
  `netmon/android.rs`: "Android doesn't allow us to do this"), so iroh
  never notices Wi-Fi ↔ cellular on its own. `network.dart` already turns
  the channel's events into `Tunnel.reconnect`, which calls
  `endpoint.network_change()`. On Android the channel is a
  `ConnectivityManager.NetworkCallback` giving the same event as
  `NetworkPath.swift`: `{satisfied, interfaces: ["wifi"|"cellular"|"wired"|
  "loopback"|"other"…], expensive, constrained}`; `expensive` is
  "not unmetered", `constrained` is Data Saver.

## 3. How the tunnel library is built and packaged

Through the existing native-assets hook, unchanged in shape; no second
build, no hand-copied `jniLibs`. Read in the pinned sources (Flutter 3.50's
`flutter_tools`, `native_toolchain_rust` 1.1.1, FRB 2.13.0):

1. Gradle runs the variant's `flutter assemble` with the variant's minSdk.
2. Flutter runs `hook/build.dart` per ABI. `native_toolchain_rust` maps
   arm64 → `aarch64-linux-android`, x64 → `x86_64-linux-android`, points
   Cargo's linker and `CC`/`CXX`/`AR` (ring and zstd compile C) at the NDK's
   `<triple><minSdk>-clang` wrappers, and runs `cargo build --release
   --target …` with the pinned Rust (rustup installs the toolchain's listed
   targets on first use).
3. The `.so` becomes a code asset; Flutter copies it to
   `build/…/jniLibs/lib/<abi>/libclaktory_tunnel.so` and its Gradle plugin
   adds that folder to the variant's generated `jniLibs`, so AGP strips,
   aligns and packages it like any native library.
4. At run time FRB opens it with `dlopen("libclaktory_tunnel.so")`.

**Handoff to Tomás** (his files; small diffs, with tests, for review):

- `rust/rust-toolchain.toml`: add the two Android targets. Note: rustup
  then fetches their standard libraries (~100–200 MB, once, into the shared
  `~/.rustup`) the next time anyone builds the app; it belongs in the same
  approval as the SDK.
- `rust/Cargo.toml`: `[target.'cfg(target_os = "android")'.dependencies]
  jni-sys = "0.4"`: already in `Cargo.lock` at 0.4.1 through iroh's
  resolver, so no new crate; two raw calls don't need the `jni` wrapper.
- `rust/src/lib.rs`: `#[cfg(any(target_os = "android", test))] mod android;`
  (its tests run on the Mac).
- `rust/src/api/tunnel.rs`: in `open_tunnel`, before `device_endpoint`,
  `#[cfg(target_os = "android")] crate::android::ready()?;` so a tunnel
  can't start with iroh's DNS uninitialised (§4).
- `hook/build.dart`: add `androidTriples` (`aarch64-linux-android`,
  `x86_64-linux-android`) to the triples whose
  `CARGO_TARGET_<triple>_RUSTFLAGS` the hook sets, and in `rustFlags()`
  give them `-C link-arg=-Wl,-z,max-page-size=16384` beside the home-folder
  remap every target already gets (edf589a). **The explicit 16 KiB flag is
  required, not optional:** `native_toolchain_rust` adds the same flag
  only when it finds no rustflags anywhere, and setting the Android
  triples' variable for the remap is exactly what switches its helper off.
  Without the flag the build would lean on NDK r28's default alone; the
  TestFlight lesson is not to rely on that: say it, and verify it (§6). It
  doesn't touch the iOS triples' `-C strip=none`. A test,
  `app/test/android_build_test.dart` (Tomás's, with the hook), keeps the
  triples, the flag and `rust-toolchain.toml`'s Android targets in step.

(Before edf589a the helper would have applied on this Mac: no
`.cargo/config*` exists in the repository's ancestors or in `~/.cargo`.
Once the hook sets the Android triples' flags, it never does.)

**No segmentation offload on Android.** iroh's QUIC hands a burst of
packets to the kernel in one send (UDP GSO) on Linux and Android, and on
no other device. On the Android emulator (API 36, MTU 1500) such a burst
vanished without an error. Every upload of more than about 4 KB on the
wire stalled until the connection was lost 5–9 s later, while small
messages, compressible ones and everything downloaded got through. The
iPhone sent the same files over the same tunnel without a drop (Pesci). A
matched A/B (Doppio, 53638636, the same sandbox, byte-identical 5,698 B
and 400 KiB random files through the real picker): the unmodified build
lost both, and the same build with only GSO off delivered both, byte for
byte. So `device_endpoint` turns it off on Android
(`enable_segmentation_offload`, every other iroh default kept). A
phone's uploads are small, so sending packet by packet costs nothing that
matters, and nothing tells us every phone's driver handles GSO. Owed:
uploads on a real phone over Wi-Fi and cellular, and (for information
only) whether a real phone's driver drops GSO bursts too.

## 4. The JNI bootstrap

iroh 1.5's default DNS resolver (`n0-dns-resolver` 0.1.1) reads the active
network's DNS servers through JNI, from a JavaVM and a Context published to
`ndk_context` (`iroh::dns::install_android_jni_context`). Nothing publishes
them for us: FFI's `dlopen` doesn't call `JNI_OnLoad`, and nothing in
Flutter knows about `ndk_context`. Without them the lookup fails (it's
wrapped in `catch_unwind`) and iroh quietly uses public fallback
nameservers, ignoring the phone's own and its VPN's: not acceptable as
working DNS.

**Design.** `app/rust/src/android.rs` (mine), Android-only:

```rust
// Called once, by ClaktoryApplication.onCreate, before any Dart runs.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_claktory_app_TunnelBootstrap_nativeInstall<'a>(
    mut env: EnvUnowned<'a>, _class: JClass<'a>, application: JObject<'a>,
) -> jboolean
```

- The JavaVM comes from the calling `JNIEnv` (`GetJavaVM`), so no
  `JNI_OnLoad` export is needed.
- The context is a **global** reference to the `Application`, made here and
  never deleted: `ndk_context` requires both pointers to live until the
  process exits, and a local reference dies when this call returns. Never
  an Activity (recreated on rotation) and never `JNI_OnLoad`'s reserved
  argument, as iroh's doc example passes.
- A `OnceLock` makes it idempotent: a second call does nothing and returns
  true; a failure (no VM, no global ref) returns false and leaves the state
  unset.
- `ready()` returns an error ("the private connection isn't set up on this
  device") when nothing was installed; `open_tunnel` calls it first (the
  handoff above), so a missing bootstrap fails loudly instead of resolving
  through fallbacks.

Kotlin: `ClaktoryApplication.onCreate` calls
`System.loadLibrary("claktory_tunnel")` then
`TunnelBootstrap.install(this)`. Loading through `System.loadLibrary` is
what lets the JVM bind the native method; FRB's later
`dlopen("libclaktory_tunnel.so")` from Dart gets the same loaded instance
(same soname, same namespace). **That's an assumption until proved**, and
`open_tunnel`'s `ready()` proves it without any new API: if Dart had a
second copy, its bootstrap would be empty and the tunnel would refuse to
open.

Things to prove on the phone, not just the emulator: the DNS servers iroh
uses are the phone's (log the count, never the addresses), with Wi-Fi,
cellular and a VPN; starting with no network at all doesn't crash
(`getActiveNetwork` returns null then); the R8 release build still binds
the native method.

**Private DNS, for later.** iroh sends plain UDP queries to the servers
`LinkProperties.getDnsServers()` lists. With Android's Private DNS on, the
phone's own lookups go encrypted to the chosen provider, but iroh's (relay
names, n0's address lookup) don't. Not a boot-proof blocker; the fix is a
custom iroh resolver over Android's `DnsResolver` (API 29+) or upstream.
Raised with Mike as a product decision.

## 5. The device's credentials (package A.2)

What `factory/device`'s `connections` / `setConnections` keep: the map
`{current, saved, keys, account}` exactly as `DeviceConnectionStorage`
sends it, where `keys` holds this device's iroh key per pairing code and
`account` is `DeviceAccount.toKept()`, `{key, service, email}`, `key`
being the raw account seed. Those seeds are what the person's Claktories
and the account service know this phone by; losing or cloning them is
losing or cloning the device. The iPhone keeps the same map in the
Keychain, this device only, after first unlock.

**Not EncryptedSharedPreferences** (androidx security-crypto is
deprecated) and never plain SharedPreferences: a Keystore key protecting a
small file of our own, because the app already owns the channel and the
schema is one map (spec §4).

### The key

- AES-256-GCM, generated in Android Keystore under the alias
  `claktory.device.v1`, purposes encrypt and decrypt, no padding,
  randomized encryption required, so Keystore makes a fresh 12-byte nonce
  for every write. Never exportable; the app never sees it.
- No user authentication and no biometric prompt: the app must reach its
  Claktories whenever it's open.
- StrongBox when the phone has it (`FEATURE_STRONGBOX_KEYSTORE`), else the
  TEE. Never a fallback to anything that isn't Keystore. Where it lives
  (`KeyInfo`: StrongBox, TEE or software, as on an emulator) is recorded
  for diagnostics, never hidden.
- What it protects is the file at rest. The seeds are still decrypted into
  the app's memory for each signing and tunnel call (the Rust APIs take
  raw seeds); nothing here claims hardware-only signing.

### The file

`noBackupFilesDir/connections.v1`: never in cloud backup or device
transfer by location, and also excluded by the backup and extraction rules
(§2), so a restore can't carry it.

```
"CLKD"  format u8 = 1  key version u8 = 1  nonce length u8 = 12
nonce (12)  ciphertext + GCM tag (16)
```

- The header and the application id (`com.claktory.app` or `.dev`) are
  the GCM additional data: a changed header, or Claktory Dev's file read
  by Claktory, fails authentication.
- The plaintext is UTF-8 JSON, `{"schema": 1, "current", "saved", "keys",
  "account"}`, every value of the map kept, none invented.
- Writes are atomic: encrypt, write a temporary file beside it, fsync,
  rename over the old one (`AtomicFile`). The last good file stays until
  the new one is complete. Decrypted bytes are cleared after use where the
  JVM lets us (byte arrays, not Strings).
- A new key version (rotation, a new format) reads the old file, writes
  the new one, and deletes the old key only after that write succeeds.

### Reading, and what can go wrong

Every read ends in exactly one state, and each failure is its own error
code, never an empty map:

| State | Cause | `connections` answers | The file |
|---|---|---|---|
| Fresh | No file (first run) | `{}` | none |
| Read | Key there, file authenticates, schema known | the map | kept |
| `credentials_key_missing` | File there, key gone: restored or transferred onto another phone, Keystore cleared | error | kept |
| `credentials_key_invalidated` | `KeyPermanentlyInvalidatedException` | error | kept |
| `credentials_unreadable` | Bad magic, truncated, tag fails, JSON broken | error | kept |
| `credentials_newer_version` | Written by a newer app (a downgrade) | error | kept, untouched, for the newer app |
| `credentials_unavailable` | Keystore failed for another reason (busy, provider error) | error | kept; read again next launch |

- **After any failed read, `setConnections` refuses**
  (`credentials_read_failed`) and never touches the file, until a read
  works again (the app retries `credentials_unavailable` by itself) or the
  person starts over. A failed read can't turn into an empty map that the
  next write saves over the person's real identity. A write before any
  read reads first, and is refused if that read fails. (As on the Mac and
  iPhone, `ConnectionStore.swift`.)
- **Starting over is explicit.** A new method, `resetConnections`, called
  only when the person chooses to, moves the unreadable file aside
  (`connections.v1.unreadable`, one copy kept, replaced by the next) and
  deletes the key; the store is then Fresh. Clearing this phone's copy is
  not revoking it: the person forgets the device on their Claktory and
  signs out of the account the way they do today.
- **Never a new identity silently.** The store never makes, re-keys or
  copies a seed; only the existing Dart flows (pairing, signing in) make
  one, after the person has chosen to.

**The shared Dart side doesn't show any of this yet.** `Connections.load`
(`connections.dart`) catches a failed read and carries on with nothing,
and `_changed` logs a failed write and carries on. On Android, with the
rules above, the identity is safe, but the person would see an unpaired
app, and pairing again would live only in memory until the next launch.
It needs a state the app shows ("Claktory can't read this phone's
sign-in and connections", with Start over). The iPhone has the same
defect today (an unreadable Keychain item looks unpaired). Owners, named
by Mike: Kenji the shared Dart (surfacing the codes, the state, Start
over), Tomás the Apple side of `resetConnections`, Hana the words, Katya
the Android binding; I supply the Android store's tests against Kenji's
interface at A.2. Until it lands, A.2 can't count as passing "explicit
recovery failures".

### As built

`CredentialStore.kt` (the envelope and the states above, plain JVM),
`KeystoreSealer.kt` (the key), `DraftStore.kt`, and `DeviceChannel.kt`
(`factory/device`: the stores on one background thread, answers on the
main one; `capabilities`; `cameraAccess` answers `unavailable`, so the
pair screen opens on Paste code; `qrCode` answers null; the picker and web
sign-in aren't implemented yet). The stores are one per process, not per
engine. Proofs: `CredentialStoreTest` (JVM, every state, the envelope's
bytes, nothing kept in logs or errors) and `KeystoreStoreTest`
(instrumentation, the real Keystore under its own alias: round trip, key
not exportable, a fresh Keystore nonce per write, deleted key, flipped
byte, the other flavor's file, start over, nothing kept in logcat).

### What's never written anywhere

Seeds, the account key, the tunnel's capability path and pairing codes
never appear in logs (logcat or Dart), in exception messages or
`PlatformException` details (the Dart side logs those), in test output or
in build artifacts. Errors carry only the codes above and a category. The
Kotlin map type has no `toString` that prints values. Tests check it:
instrumentation reads the app's own logcat and every error message after
the failure cases and fails on any seed or capability substring.

### Drafts

Unsent drafts (`drafts` / `setDrafts`) are a separate store: a private
file, written atomically, excluded from backup like everything else, not
encrypted with the credentials' key and never reset with them.
Recordings and attachment copies are temporary files in the cache folder,
cleaned up after sending or cancelling.

### Direct messages' keys (E6, dms-e2ee.md §5.4)

`factory/dm-keys` (contract: `app/lib/people/dm_keys.dart`) keeps the
identity, leaf and store keys the app's Rust makes: opaque bytes under a
name. Native code never makes or uses them. `DmKeys.kt` holds the parts:

- **Where:** one file per name, `no_backup/dm-keys/<name>.key`, written
  atomically. Like everything else, no backup or device transfer takes
  it (the rules exclude every domain, and `backup_exclusion_check.sh`
  covers `no_backup/`).
- **The key:** sealed by a Keystore key of their own,
  `claktory.dm.v1` (AES-256-GCM, StrongBox when there is one, no user
  authentication, as above). Starting over on the connections deletes
  only `claktory.device.v1`, so it never makes the DM keys unreadable.
- **The envelope:** `"CLDM"`, format 1, key version 1, nonce length 12,
  then the nonce and the ciphertext with its tag. The additional data is
  the header, the package name, a zero byte and the name, so a file
  moved to another name, or the other flavor's file, fails.
- **Reads:** with no completed file, `get` answers null. A file that's
  there but can't be read answers `unreadable`, never null, whatever the
  cause: its key gone, damage, a newer format, Keystore refusing.
  Absent means "set up again"; unreadable must not. Bad names (anything
  but `[a-z0-9_-]{1,32}`), values over 4 KiB and failed writes or
  deletes answer `failed`.
- **`available`:** seals a random value, writes it, reads it back and
  opens it through the real key and folder, then removes it. There's no
  fallback, so false turns People's messages off on the phone. The
  emulator's Keystore is software; on a phone it's the TEE or StrongBox,
  and the log says which when the key is made.
- **`folder`:** the DM store's folder (the app's Rust puts `store.db`
  and its journal there): `no_backup/dm`, made if missing, the same path
  every launch, `failed` if it can't be made. Its rows are sealed with
  the `store` key, and like everything else it's excluded from backup
  and transfer.
- **Threading:** calls run on the stores' thread, one at a time, and
  answer on the main one.

Proofs:

- `DmKeyStoreTest` (JVM) covers every state, every flipped byte, moved
  and other-app files, unfinished writes, names, and that no log or
  message carries a key.
- `DmKeysTest` (instrumentation, real Keystore) covers the round trip,
  that the key can't be exported, a deleted key, starting over on the
  connections, and the running app's channel through Flutter's codec.

A real phone's TEE is owed.

### Copy code's secret on the clipboard (E5)

`factory/secret-clipboard` (`SecretClipboard.kt`, Dart:
`app/lib/people/secret_clipboard.dart`):

- **`copy {text, seconds}`** puts the text under the label
  `Claktory code`, marked sensitive (`android.content.extra.IS_SENSITIVE`
  in the description's extras). Android 13 then hides it in its preview,
  and keyboards keep it out of their history. It answers a token.
- **`clear {token}`** clears the clipboard only while it still holds
  that write. From Android 8, that means the label and the time the
  system took the clip are unchanged. Before Android 8, it means the
  label and the text's SHA-256, and the text is read only under this
  app's label. Anything else, including another app's clip, Flutter's
  own copies or a later Copy code, is left alone. From Android 10 a
  backgrounded app can't see what's there, so `clear` does nothing then
  and keeps the token for a later `clear`.
- **Expiry:** Android has no expiry of its own. `copy` puts the time the
  code expires (now + `seconds`, in ms since the epoch) in the
  description's extras as `com.claktory.EXPIRES_MS`, beside
  `IS_SENSITIVE`. The app calls `clear` when `seconds` have passed, but
  a token lives only as long as the app's process.
- **`sweep`** → the expiry still ahead, or null. The app calls it at
  launch and whenever it comes back to the front. It reads only the clip's description, never its
  text, so Android shows no paste notice. If the label is
  `Claktory code` and `EXPIRES_MS` has passed, it clears the clipboard
  and answers null. If that time is still ahead, it answers it (ms since
  the epoch), so the app can sweep again then. It also answers null when
  there's nothing of ours, or a code with no expiry. That covers a code that expired while the app was
  stopped or away (row 181). The expiry rides in the clip, so the app
  keeps nothing of its own. Like `clear`, `sweep` does nothing while
  Android won't say what's there: from Android 10, until the app's
  window has focus. The host also sweeps each time the window gets focus
  (`onFocus(true)`), so a sweep at launch doesn't depend on when the
  app's own call comes. After any sweep or copy that leaves a code with
  an expiry ahead, the host sweeps again at that moment, one pending at
  a time. So a code copied before the app was stopped, and still
  unexpired when it came back, goes at its expiry even if the app stays
  in front (row 185). A sweep leaves `clear`'s tokens alone. Any app
  can label a clip `Claktory code`, so an expiry more than an hour
  ahead (twice the longest a code lasts) isn't treated as ours: it's
  left alone, nothing is scheduled for it, and the host's delay is
  capped at that hour as well. Before that cap, a forged
  `Long.MAX_VALUE` overflowed Handler's time, which made the host sweep
  over and over on the main thread.

Proofs:

- `SecretClipboardCoreTest` (JVM, with timestamps and without).
- `SecretClipboardTest` (instrumentation, the real clipboard from the
  running app, including `sweep` and the channel's `copy` and `sweep`).

### Proof owed in A.2

Instrumentation tests on an emulator and a real phone: round trip of the
complete map (account included); every failure state above produced on
purpose (delete the key, flip a byte, write a newer version, a file from
the other flavor) and answered with its code, the file kept; a write
refused after a failed read; reset only when called; no seed or capability
in logcat or errors; the file absent from an `adb backup`/`bmgr` backup
and from a device-to-device transfer test; identity unchanged across
relaunch and process death; reinstall starts Fresh, never with an old
identity.

### The tunnel's local listener (A.2)

Any app with `INTERNET` reaches 127.0.0.1, so the tunnel's capability
path (81cc2b4, 0866ac8) is the whole gate between another app and this
device's identity. Reused, not forked. Proofs owed, from Viktor's review:

- A second app (another UID) on the same phone, against a discovered-device
  pairing on a disposable Claktory: no path, a wrong path of the right
  length, the right prefix with a wrong tail, slow and oversized requests.
  Each is closed, and nothing is dialled (the backend sees no session).
- The capability URL lives only in the process, used by `dart:io`: never
  in an Intent, the clipboard, a Custom Tab, a WebView or any URL handed
  to the system, and never in logs, errors or artifacts (above).
- If any Kotlin or Java code ever makes HTTP calls, `network_security_config`
  allows cleartext only to 127.0.0.1, never globally. (`dart:io` sockets
  aren't governed by it.)
- Backend sign-out refuses a discovered device's reconnection while code
  pairing still works (9174b359).

### A.2 results (2026-11-21, emulator only)

On the android36 emulator (API 36, arm64, 4 KiB pages), against a QA
sandbox (`scripts/qa.sh`), never the dev or real Claktory:

- `KeystoreStoreTest`: 6/6 with the real Keystore. `CredentialStoreTest`
  and `DraftStoreTest`: 22/22 on the JVM.
- Claktory Dev, debug, and Claktory, release (R8, signed with the release
  key): paired by pasting a code, allowed, connected; force-stopped and
  opened again: still connected, no pairing. The backend logs
  `kind=Phone`, and the pending device says `DEVICE_KIND_PHONE`.
- A byte of `connections.v1` flipped: the app shows "Claktory can't read
  this phone's sign-in and connections" with Try again and Start over;
  Start over moves the file to `connections.v1.unreadable`, deletes the
  key, and the app opens on pairing. The old file put back, its key gone,
  as a restore onto another phone would be: `credentials_key_missing`,
  the same screen. Logcat shows only the codes.
- The key: made on the first write, "in software" on the emulator (no TEE
  there). A real phone's TEE or StrongBox is still to be seen.
- The loopback listener, probed as another UID (uid 2000, through
  `adb forward`, whose far end adbd opens on the phone) on both of the
  app's tunnel ports, while the app was connected: no path, nothing sent,
  a wrong path of the right length, one longer, one shorter, a 2 KB
  request line, a byte a second, a TLS hello, a POST. Every one closed
  with no byte answered: at once for a full wrong line, after the 10 s
  limit for silent, slow or non-HTTP ones. The sandbox's log shows no
  connection from any of them, and the app stayed connected. The right
  prefix with a wrong tail can't be tried from outside the process without
  the secret; the tunnel's Rust tests cover it (81cc2b4, 0866ac8). The
  pairing was by code; the gate runs before anything is dialled, the same
  for a discovered device.
- A discovered device (2026-11-22, android36-ps16k, a QA sandbox with its
  own account service, reached through `adb reverse`, with no app
  change). Sign-in passed: paired by code, the phone signed in by email
  through the sandbox's service (the code from its mail), and Your
  Claktories listed the sandbox. After Remove the phone stayed signed in
  and still listed it. The discovered Connect itself was NOT REACHED in
  QA: the account service holds a Claktory's endpoint ids and relays,
  never its addresses, and a sandbox's relay leads nowhere, so the phone
  has no route to it (a code carries addresses; the account doesn't). The
  other-UID question is covered by the probe above, since the gate runs
  before any dial however the phone connects (Prosciutto's call). The
  account assertion, the number and Allow are shared Dart that runs the
  same on the iPhone, and Android's relayed dialling passed in #214's
  relay run.
- No pairing code, token or capability path in the app's logcat.

Still owed: a real phone (the friend's first session is the device
acceptance), backup and transfer exclusion on a phone with Google's
transport (the emulator's local one passes, §10), process death under
memory pressure, and a discovered device connecting on a real phone over
the real relay.

### Release signing

One key signs every Claktory APK that leaves this Mac, so an update
installs over the last one: RSA 4096, PKCS12, 30 years, `CN=Claktory,
O=Claktory`, certificate SHA-256 `a4cf3493…c34dd41e`. It was made on
2026-11-21 and lives outside the repository, with its passwords in a 0600
`key.properties` beside it, until the vault can hold it (#252); its loss
would mean no update could install over the friend's app, so the vault
copy is owed. Fugo's ruling: any agent running as Matt's user can read it
there (medium-low: a forged update still has to reach the phone); once
#252 lands it moves into the vault, granted only to whoever builds
releases, without ask-each-time (Matt: nothing that puts him in the loop
for each use), and the file here is deleted. Before
that, Matt keeps an offline copy: losing it is the irreversible risk. The build reads it with `-PclaktoryKeyProperties=FILE`
(or `ORG_GRADLE_PROJECT_claktoryKeyProperties`). For Google Play later,
the same key goes to Play App Signing as the app's own, so installs from
the link and from Play stay one app.

`versionCode` has to rise with every APK, or Android refuses the update:
Claktory's version, major × 10,000,000 + minor × 100,000 + patch × 100 +
a rebuild count (v0.1.15 → 101500), with `--build-name` the version.
`tools/release_apk.sh vX.Y.Z [REBUILD] --key FILE --out DIR` does all of
it, and also stamps `FACTORY_VERSION` into the Dart: without it the app
calls itself "dev", which turns off its version checks against the
backend and shows "dev" in its footer (the first friend APK, 101500, was
built so; 101501 replaced it). `--keystore P12` names the key's keystore
over FILE's `storeFile` (Gradle's `claktoryKeyStore`). It's for builds
from the vault, which hands a command both files at fresh temporary
paths, so no `storeFile` written into FILE can point at the keystore.

The app reads its own `versionCode` through `factory/device`'s
`appVersionCode` (no arguments). It answers a Long, read from the package
manager each time, with nothing kept, so the Android update notice can
compare it with claktory.com's `android/latest.json`. The rebuild count
matters there, so it's never guessed from the version name. A failure
answers `unavailable`. `AppVersionCodeTest` checks it against
`dumpsys package`.

An update keeps the pairing (2026-11-22, android36-ps16k, a QA sandbox).
The friend APK exactly as published (0.1.15, 101502, hash-checked)
paired by code, allowed with its number, and connected directly. Then
101503 from main (25e31d57, release key) went on with `adb install -r`.
Opened again, it was connected directly as the same device, with the
same endpoint key from the Keystore-sealed file, no new pairing and
nothing waiting. Every icon drew. 101502's own first dial after the paste
hung at "Connecting…" and never reached the sandbox, even after a force
stop. A second clean install connected at once. The tunnel's later
reconnect fixes (#214) likely cover it; current builds never showed it.
Still owed: the same on a real phone.

### Keyboard shortcuts and focus

Opened by touch, Android gives no view focus (targetSdk 28 and later), and
a tap doesn't give FlutterView focus either, since Flutter takes touches
itself. A key that isn't typing, such as Ctrl+F, doesn't leave touch mode,
so it reached no view until a letter was typed. MainActivity gives
FlutterView focus whenever the window gains it and nothing else holds it.
That opens no keyboard. `KeyFocusTest` checks it in touch mode, and after
a tap.

`adb shell input keycombination` can't stand in for a keyboard here: the
Ctrl down it injects carries no Ctrl meta state, so Flutter releases Ctrl
again at once, and F then arrives without it. A real keyboard's Ctrl down
carries its own meta state. Keyboard-shaped events (UiAutomation, Ctrl's
meta on every event, source KEYBOARD) open Find on the API 36 emulator
after a tap (2026-11-22). The AVD has no keyboard device, so the
emulator's EV_KEY events reach nothing. A real Bluetooth keyboard on a
phone is still owed.

### Links and the clipboard

- Any app can fire `claktory://add?code=…` at us. A link never connects
  to, or switches to, a Claktory without asking, as on the Mac; the
  question names the Claktory and says it's a new one. Katya binds it;
  the host only delivers the intent. Only verified App Links if https
  links are ever used.
- Anything sensitive the app copies (a pairing code) is marked
  `ClipDescription.EXTRA_IS_SENSITIVE` (API 33+), so it isn't previewed
  or synced.

### Shares from other apps (#366 A6)

Claktory is in Android's share sheet for text, links, images and any file
(`ACTION_SEND` and `ACTION_SEND_MULTIPLE`, `*/*`). `ShareActivity` shows
nothing. It reads the share with typed getters and starts the app's one
screen with a fresh, explicit intent. That intent holds only the text,
the subject, the files' addresses (in `ClipData`) and a token, with
`FLAG_GRANT_READ_URI_PERMISSION` and nothing else. The incoming intent is
never forwarded, so other extras, nested intents, pending intents and
write or persistable grants never reach the app. Fugo reviewed this
(#366).

`factory/shared` (`SharedContent.kt`):

- **`listen`** answers the shares that came before the app asked. After
  that, each share comes as **`received`**, in order. A share is
  `{id, text, text_cut, subject, files, error}`:
  - `id` is positive and rises for the process's life.
  - `text` is at most 100,000 characters, and `subject` at most 1,000.
    Neither cuts a character in two.
  - `files` are copies in the cache's Attachments folder, as
    `pickAttachments` makes them and prunes them after a day.
  - `error` is `too_many` (more than 20 files, none taken), `refused`,
    `too_large`, `no_space` or `copy_failed`. A share whose files all
    failed still comes, with its error. Only an empty share is dropped.
- **`discard {id}`** removes a share's copies.
- **What's read:** only `content://` from another app's provider. That
  excludes `file://` and every other scheme, this app's own provider, an
  authority that doesn't resolve, and an authority with a user or a
  port. Each file is read once into its copy, capped at 2 GB whatever its
  provider says.
- **A provider that hangs:** one that sends nothing for 30 s has what's
  being read closed, and its share fails with `copy_failed`. A read that
  doesn't end even then is left on a thread of its own, so the next
  share isn't held up.
- **Names:** names lose control, bidi and format characters (as
  factoryd's `shown_name`), and the picker's names do too.
- **What the app keeps:** shares wait in memory only, never on the
  device. If the process ends before the app uses one, it's gone.
- **Never sends:** the app lets the person choose an agent or chat and
  fills its message box as a draft.

Proofs:

- `ShareIntakeTest` (JVM).
- `SharedContentTest` (instrumentation). Its files come from the test
  APK's own providers, another package. In one case, a file of a
  provider that isn't exported is shared by the test APK's
  `ShareSender`, so only the grant can read it. With the copy held past
  `ShareActivity`'s life, that share fails if the forwarded grant is
  taken out, and passes with it.

Still owed: sharing from real apps (Photos, Files, Chrome) on a phone.

### Sharing files from Claktory (#418)

`factory/device` `shareFiles {paths, mimes, rect?}` answers as `share`
does for text: true once the person picked an app, false if they closed
the chooser or nothing could show it. The app writes the files first,
under the cache's `claktory-share/<random>/<name>`.

- **What goes:** only regular files inside `cache/claktory-share`,
  checked after resolving `..` and links (`FileShare`). Anything else, or
  more than 20 files, refuses the whole share, and nothing shows.
- **How:** `ShareFiles`, the app's own `FileProvider`, serves only that
  folder (`res/xml/share_paths.xml`). It isn't exported, so another app
  reads a file only through the address it was granted, and the grant
  is read-only. One file goes as `ACTION_SEND` with its type, several
  as `ACTION_SEND_MULTIPLE` with the type they share (`image/*`, or
  `*/*`). The addresses also go in `ClipData`, so the grant reaches the
  app picked through the chooser. An empty type is guessed from the
  name. Claktory itself isn't offered in the chooser.
- **When the files can go:** Android says which app was picked before
  that app reads anything, and an app may read later (a mail draft, a
  chat attaching as it sends). So the app doesn't delete a share's
  folder when the call answers. Folders older than a day go: the app
  sweeps them at launch, and the host at each share (Fugo), so a phone
  that never relaunches the app doesn't keep them for days.

Proof: `FileShareTest` and `ShareCoreTest` (JVM), and `ShareFilesTest`
(instrumentation). In `ShareFilesTest` the test APK's `ShareReceiver`,
another package and user, gets the send the chooser hands on. It reads
both files by their names, can't write them, and can't read a third file
in the same folder. The shell can't read through the provider either.

Still owed: sending to real apps (Gmail, Messages, Drive) on a phone.

### Saving a text file (the recovery key's Download)

`factory/device` `saveText {name, text}` (`TextSave.kt`) opens the
system's save dialog (`ACTION_CREATE_DOCUMENT`, `text/plain`, `name`
suggested). The person picks where; the text goes into the document the
dialog made, as UTF-8 through the `ContentResolver`. It answers true once
written, false when they cancelled (or a save was already open), and the
error `failed` when it couldn't be written or had no name or text.

- **The text is the vault's recovery key:** it stays in memory only
  while the dialog is open. No file of the app's holds it, and nothing
  logs it.
- **Nothing half done:** a document made but not written is deleted:
  a failed write, or an answer that comes back after Android ended the
  process (the text went with it).
- **Only another app's document:** a `content://` address whose provider
  isn't one of the app's own (`TextSaves`, user id prefix included), so
  a dialog can't make the app write the key into its own files.

Proof: `TextSavesTest` (JVM) and `TextSaveTest` (instrumentation, the
dialog stood in for by a MediaStore Downloads document).

Still owed: Google Drive and other providers as places to save, on a
phone.

### The owner's check before an approval

`factory/device` `authenticateOwner {reason}` (`OwnerAuth.kt`), as the
iPhone's and the Mac's: before the app approves a new Claktory joining
the account, or a move, the phone's owner confirms it's them. It answers
`ok`, `cancelled`, `failed` or `unavailable`, which
`app/lib/device_approval.dart` turns into what the card says.

- **How:** Android 11 and later, `BiometricPrompt` with
  `BIOMETRIC_STRONG | DEVICE_CREDENTIAL` (a strong fingerprint or face,
  or the screen lock's PIN, pattern or password); Android 10, the same
  with the screen lock allowed; before 10, the screen lock's own
  confirmation (`createConfirmDeviceCredentialIntent`). The reason is the
  prompt's title. Each call is a prompt of its own.
- **Answers:** a phone with no screen lock (`KeyguardManager.isDeviceSecure`
  false) is `unavailable`, without a prompt; closing the prompt, the app's
  screen going, or a second call while one is open is `cancelled`; an
  empty reason, too many tries or a sensor that isn't working `failed`
  (`OwnerAnswers`).
- **Permission:** `USE_BIOMETRIC`, granted at install.

Proof: `OwnerAnswersTest` (JVM), `OwnerAuthTest` (instrumentation: a PIN
set and cleared through `locksettings`; the PIN answers ok, a wrong one
doesn't, Back and the screen going cancel; the reason found in the
prompt's window). The credential screen is a secure window, so
screenshots show it black.

Still owed: a fingerprint and a face on a phone, and Android 9 or older.

### Sign in with Google for an organization

`factory/google` `idToken {clientId, clientSecret?, authorize, token,
nonce, loginHint?}` (`GoogleSignIn.kt`), as the iPhone's and the Mac's
`GoogleSignIn.swift`: joining an organization, the person signs in with
Google and only Google's ID token goes back to Dart, which hands it to the
organization's Claktory. `cancel` closes the page open now.

- **How:** Google's own page in a Custom Tab (the browser's, never a web
  view of the app's), with PKCE, the nonce Dart made, `openid email`,
  `prompt=select_account` (a `loginHint` only fills in the chooser) and no
  offline access. Google no longer sends a phone's sign-in back to an
  app's own scheme, so the answer comes back as a desktop app's does: to
  a listener on `http://127.0.0.1:<port>/oauth2redirect`, on a port the
  system picks, and the app presents the organization's `desktop`
  client. The code is exchanged over HTTPS (no cache, no redirects
  followed), with the desktop client's secret when the organization gave
  one; it's public by Google's own account, yet it's never logged or put
  in an error. The access token is dropped at once.
- **The listener:** 127.0.0.1 only. Other apps on the phone can reach it,
  so a request that isn't this sign-in's (another path, another `state`,
  compared in constant time) gets a 400 and the wait goes on, for 20
  requests and 5 minutes at most. The browser that brings the answer gets
  only "You can go back to Claktory.", with no code and no redirect
  onwards, and the app comes back over the page.
- **Answers:** the ID token; `cancelled` when the person closes the page
  or says no on Google's, or the app cancels; `busy` while one is open;
  `failed` with what went wrong otherwise. With no secure randomness for
  the verifier and state, there's no sign-in.
- **Only Google:** a release build goes only to Google's two endpoints,
  whatever it's asked. A debug build (`BuildConfig.DEBUG`, compiled out
  of release) also takes a stand-in issuer on https or on this phone's
  loopback, reached through `adb reverse`; its debug-only network
  security config lets plain http reach 127.0.0.1 and localhost and
  nothing else.

Proof: `GoogleAuthRequestTest` (JVM: the page asked for, the answer taken
only for this sign-in, a stray request first and then the right callback
completing it, the listener's limits, the exchange and its answer) and
`GoogleSignInTest` (instrumentation, through Chrome's Custom Tab and a
stand-in issuer on the phone's loopback: the ID token back and the app
over the page, saying no, closing the page, Cancel, busy).

Still owed: a real Google sign-in on a phone, with an organization's
desktop client.

### Take photo (Bruno 46437)

The attach menu's Take photo, first in the menu, as on the iPhone. The app
explains the camera before Android asks for it, using the shared
permission sheet, so the choice goes back to the app before anything
opens:

- **`pickAttachments {camera: true, rect?}`:** only the message box's
  and a card's paperclips pass `camera`. With it, on a phone with a
  camera and a camera app, the menu starts with Take photo. Choosing it
  closes the menu and fails the pick with `take_photo`.
- **`takePhoto {rect?}`:** the app calls it once the camera is allowed.
  It answers `[path]` or `[]` (cancelled, a camera app that wrote
  nothing, or a second call while one is open). Its errors are
  `camera_denied` (Android refuses an image capture intent to an app that
  declares `CAMERA` without holding it), `camera_unavailable`, then
  `too_large`, `no_space` and `copy_failed`. `rect` is ignored.
- **How:** the phone's own camera app (`ACTION_IMAGE_CAPTURE`, found
  through `<queries>`) writes to `cache/claktory-camera/<random>.jpg`
  through `CameraFiles`. That is its own `FileProvider` and authority
  (`.camera`, `res/xml/camera_paths.xml`), not exported, with a write
  grant for that one address only, so it never reaches the files
  `ShareFiles` serves.
- **Once taken:** the app removes the JPEG's GPS tags (some camera apps
  tag where a photo was taken; the iPhone's picture has none). A file
  whose EXIF can't be written fails rather than going with its location.
  It then moves the photo into the Attachments folder as
  "Photo 2026-05-11 at 14.32.05.jpg", in local time. The app never reads
  the camera app's own result data.
- **When Android ends the app** while the camera app is up, the photo has
  no one to answer. Its file goes with the sweep of files over a day old.

Proof:
- `PhotoCaptureTest` (JVM): the name, the sweep and the tag list.
- `AttachmentCopiesTest` (JVM): adopt.
- `PhotoCaptureTest` (instrumentation, API 36):
  - the menu offers Take photo only when asked, and hands the choice back;
  - a stand-in camera app writes a GPS-tagged photo through the address
    it was handed (the `.camera` authority, a write grant, the address
    in ClipData), and the result is one attachment with no GPS tags, the
    rest of its EXIF kept, and the camera's file gone;
  - cancelled and empty results answer `[]` and leave nothing behind;
  - a second call answers `[]`;
  - without the camera allowed, it answers `camera_denied`.
- The emulator's own camera app, by hand (`-e camera_by_hand true`): a
  75 KB photo was attached.

Still owed:
- a real phone's camera apps, including one that tags location;
- a phone short of memory that ends the app mid-photo.

While the release app is installed beside Claktory Dev on the same
emulator, `factory://` has two handlers. Android then shows a chooser,
so `WebLinksTest`'s pairing-code case can't pass. The chooser left open
also blocks the next test's launch.

Viktor reviewed §4 and §5 on paper (no changes to §5) and keeps them in
the threat model as "design reviewed, proofs owed in A.2". Private DNS is
not a security boundary: relays are untrusted and the backend's key is
pinned, so spoofed DNS costs availability and leaks metadata only.

## 6. The artifact gate

`tools/check_artifact.py` is the Android cousin of `scripts/check-macho.py`:
it refuses an artifact that would fail on a phone, from what's in the file,
before it goes anywhere. Arjun's `scripts/android/verify.sh` runs it on
every release candidate; the rules are mine.

For every `.so` (alone, in an APK, a split-APK set or a bundle):

- 64-bit little-endian shared object; machine matching its `lib/<abi>/`;
  only the ABIs the app ships.
- Every LOAD segment aligned ≥ 16 KiB, offset and address congruent.
- RELRO: the range the loader makes read-only, rounded out to 16 KiB, may
  not cover writable data outside RELRO. (Not "RELRO must end on 16 KiB":
  Flutter's own engine ends mid-page with nothing writable after it, and
  loads fine.)
- NDK-linked libraries carry `.note.android.ident` with an API ≤ minSdk.
- Dependencies are Android's own libraries or shipped beside it.
- The tunnel exports what Dart and Java look up by name: FRB's core
  symbols, every `frbgen_*` in the generated Dart binding (read from it, so
  regenerating can't drift), and the bootstrap's JNI method.
- No `.debug_*` sections shipped (AGP strips them; if it can't find the
  NDK's strip it warns and ships them unstripped, and this catches it).
- No home-folder paths in the binary (`/Users/<name>/`, `/home/<name>/`):
  the hook remaps them to `~`.

For every APK: libraries stored uncompressed at 16 KiB offsets (what
`zipalign -c -P 16` checks; `extractNativeLibs` stays false), every shipped
ABI folder holding the tunnel, Flutter and (release) the Dart code, and
none without them. For a bundle: the same per ABI, plus bundletool's
`dump config` must show `PAGE_ALIGNMENT_16K`; without bundletool it fails
closed.

**Evidence so far:** 29 tests (`python3 -m unittest discover -s
app/android/tools`), synthetic fixtures for each failure (4 KiB LOAD,
RELRO overlapping writable data, wrong machine, API too new, missing note,
unshipped dependency, missing FRB/bootstrap export, debug info, executable,
compressed or misaligned APK entries, a stray 32-bit ABI, an ABI without
the tunnel, no libraries, an unchecked bundle, a bad split). LLVM's
`objdump` reads the fixtures as the verifier does, and the verifier runs on
Flutter 3.50's real release `libflutter.so` for arm64 (from the engine
cache): API note 24, 64 KiB alignment, dependencies all Android's, RELRO
fine; its only problem is the debug info AGP strips. The macOS build of the
tunnel exports exactly the FRB set the verifier requires.

**Still owed before it's trusted on our own artifact:** the first real
Android build run through it and through the NDK's tools (`llvm-readelf
-lW`, `zipalign -c -P 16 -v 4`, `bundletool dump config`, Google's
alignment check script), and differences resolved in the verifier, not
hand-waved. Then the release install on a 4 KiB and a 16 KiB system
(`adb shell getconf PAGE_SIZE`), not page-size compatibility mode.

**Results (2026-11-22, emulators only).** The verifier passes today's
release APK (arm64 + x64) and AAB (`--bundletool`: `PAGE_ALIGNMENT_16K`),
and `zipalign -c -P 16 -v 4` agrees. A library the pinned NDK links at
4 KiB pages is refused (alone, and inside an APK, which then fails), one
linked at 16 KiB passes (`test_check_artifact.RealNdkLink`). The friend
APK path runs it: ops `release-apk.sh` → `release_apk.sh` →
`check_artifact.py`, before signing is checked. At runtime, the arm64
prod release (R8, signed with the debug key, local only) on
android36-ps16k (`getconf PAGE_SIZE` 16384, API 36): cold launch in
2.4 s, `libclaktory_tunnel.so` and `libflutter.so` loaded straight from
the APK, the JNI bootstrap read the DNS servers, Dart drew the pairing
screen, no crash. On android36 (4 KiB) the same release paired and
connected in A.2. Pairing over the tunnel on 16 KiB pages (android36-ps16k,
main 73555661, a QA sandbox): Claktory Dev, debug and then the R8
release, each freshly installed, pasted a code and went through the
confirmation sheet. Its code matched the sandbox's endpoint id, and the
phone's four digits matched the sandbox's waiting device (a phone). Once
allowed, each connected directly. Force-stopped and opened again, each
was still connected with no new pairing. No token or `factory://` in
logcat. Still owed: a physical phone of each page size.

**Reproducible.** The release APK of a commit is the same, byte for
byte, every time `release_apk.sh` builds it with the same toolchain,
version and key. Two builds of 12dd2baac3, each from a fresh export,
matched (with a throwaway key; the release key's RSA signature is just
as deterministic). Two things stood in the way, found by building one
commit three times (twice in the checkout, once from an export elsewhere)
and comparing the APKs entry by entry:

- AGP puts its dependency list, encrypted to Google, in the signing
  block, differently every build: left out of the APK
  (`dependenciesInfo.includeInApk = false`; the bundle keeps it for Play).
- Dart's snapshot (`libapp.so`) keeps the absolute path of
  `.dart_tool/flutter_build/dart_plugin_registrant.dart`, which Flutter
  generates (dart-lang/sdk#55282, open), so a build in a home folder put
  that path, the user's name with it, into the APK. `release_apk.sh` now
  builds a `git archive` of the commit in one fixed folder,
  `/tmp/claktory-android-release`, so the only path inside is that one.
  `/tmp` is everyone's, so the folder must be this user's alone: made
  700 under umask 077, and the build refused unless it's a real folder
  (not a link), owned by the user, mode 700. A folder another user made
  first would let them swap the source mid-build and have it signed with
  the release key (Fugo, MEDIUM). Fugo checked it on 2026-11-22: a
  root-owned folder, links to a root-owned one and to one of the user's,
  and the user's own at 755 were all refused before anything was
  exported. The user's own at 700 passed, and an absent one was made 700.
  Once checked, nobody else can write in it, and `/tmp`'s sticky bit
  stops anyone renaming it, so no race is left before the build.

The Rust library already came out the same from both paths (its paths
are remapped, §3), and so did everything else. To check a published APK,
build its commit and version with this script on the same toolchain
(`toolchain.properties`) and compare: with another key, every entry of
the zip matches and only the signing block differs (there are no v1
signature files, minSdk 24); with the release key, the whole file does.

The app bundle Play takes is just as reproducible: `release_apk.sh
--bundle` builds it in the same folder after the APK. It's checked by
the verifier (16 KiB through bundletool), by jarsigner ("jar verified";
not `-strict`, which fails any self-signed key with no timestamp, the
release key included), for its versions, and for being signed with the
APK's certificate. Two runs of 05f9de729e with a throwaway key gave the
same bundle and the same APK, byte for byte. Neither the bundle nor its
debug symbols hold a home-folder path or the user's name.

For Play's crash reports, the bundle carries R8's mapping and the native
libraries' symbol tables (`debugSymbolLevel = "SYMBOL_TABLE"`), and the
script checks that both are in it. It also puts
`claktory-<version>-<code>-mapping.txt` and
`-native-debug-symbols.zip` beside the `.aab` for the Console. The
APK's libraries stay stripped: 101701's and 101702's tunnel library are
the same bytes.

With Play App Signing, Play signs what it installs with the app key (our
release key, M11), and we sign the bundle with a separate upload key:
`--upload-key FILE`, checked against that keystore's certificate and
refused if it's the app key. The APK for the link stays signed with the
app key. Two runs of 6f2b7e9c with a throwaway upload key gave the same
APK, bundle, mapping and symbols, byte for byte.

## 7. The boot proof, step by step

Once Arjun has installed the tuple (Matt's approval, through Mike):

1. `doctor`: the machine matches `toolchain.properties`, no ambient
   overrides.
2. Tomás lands the §3 handoff; I land `android.rs` with its host tests.
3. Generate and review the host (§2), dev flavor, debug then release.
4. Verifier on the debug APK, then on the release AAB and its split APKs
   from bundletool, the bad fixtures still refused.
5. Release APK on an arm64 emulator (and a 16 KiB image if this Mac runs
   one): process starts, bootstrap installed (asked through FRB), the
   tunnel opens to an isolated dev or QA Claktory, the app connects
   direct and through a relay, and reconnects after a network change.
6. Write the manifest: source hash, the tuple as found, every artifact's
   SHA-256, verifier output, kept beside the build with matching symbols
   and the R8 mapping.

### Results (2026-11-21, emulator only)

Toolchain as pinned (Temurin 21.0.13.1, SDK 36, build-tools 36.0.0, NDK
r28c, emulator 37.3.10, one Android 36 arm64 google_apis image, 4 KiB
pages). Against the dev Claktory:

- The tunnel cross-compiles for `aarch64-linux-android` at API 24; the
  verifier and `llvm-readelf` agree on it (16 KiB LOADs, API note 24,
  libc/libm/libdl only, FRB and bootstrap exports, no home paths).
- Debug and release (R8) APKs, arm64-v8a + x86_64, pass the verifier and
  `zipalign -c -P 16`. The release AAB passes too (bundletool 1.18.3:
  `uncompressNativeLibraries` with `PAGE_ALIGNMENT_16K`), and so do the
  split APKs bundletool makes from it.
- 16 KiB: those split APKs, installed with bundletool on the Android 36
  `google_apis_ps16k` image (`getconf PAGE_SIZE` 16384), run natively
  (`pageSizeCompat=0`): the DNS count, pairing, Allow, the conversation.
- Release APK on the emulator: the bootstrap installs before Dart, and
  iroh's resolver reads the phone's DNS (`The private connection reads 1
  DNS servers from this phone.` in logcat, the count of
  `nativeSystemDnsServers`); FFI loads the same library (`open_tunnel`'s
  `ready()` passes); pairing by pasted code, Allow, the workspace, and a
  message sent and shown back ("Sent from Android emulator release").
- Direct ("Connected directly…") with the code's addresses; relayed
  ("…by an indirect route…") with a code stripped of them.
- factory/network: Wi-Fi off, the tunnel was back over cellular in ~1.5 s;
  Wi-Fi on, back in ~5 s. NetworkPath's JVM tests 5/5.

Findings:

- `flutter build` builds armv7 too unless told `--target-platform
  android-arm64,android-x64` (Gradle's `abiFilters` doesn't reach Flutter's
  assemble), and the hook then fails for want of an armv7 Rust target. The
  build scripts must always pass it.
- Relay-only, the first connection after Allow took ~2 minutes of 8-second
  dial timeouts before it came back (direct: at once). Not diagnosed: the
  app has no Rust logs on Android. Watch for it on a phone.
- Flutter warns that a launch intent not sent by the app itself "will be
  IGNORED in release builds" (stricter entrypoint verification): matters
  for links (§5), not for the launcher.
- Shared, not native: a pasted code with a broken %-escape throws inside
  the paste form's build (`parsePairingCode` → `Uri.queryParameters`), and
  the form disappears; `phone_test.dart` taps the first "Builder", which
  on Android is the header (agent settings), so it never finds Send.
- The connection isn't kept across launches yet (no `factory/device`
  store until A.2), and the backend sees `kind=Unspecified`.

Emulator success ends at "the build works". **Native acceptance stays open
until the same release build does this on a real phone** (Matt's, or one
he provides), on 4 KiB and 16 KiB systems.

## 8. Contract notes for the capability adapters (from Katya's B.1)

- `NativeRecorder.access()` (`recorder.dart`) maps only `granted`,
  `undetermined` and `restricted`; any other string, `unavailable`
  included, becomes denied. A phone without a microphone must surface as
  unavailable through a `PlatformException`, or the Dart mapping changes
  first (Tomás's file); don't answer `unavailable` and assume it's honored.
- `DeviceCamera` maps every `CameraAccess` name, but its denied screen
  assumes Settings is the only way back. Android can ask again after a
  first denial (until "don't ask again"), so the native side has to tell
  "can still ask" from "Settings only" and the shared UI has to map it,
  deliberately, with Katya and the file's owner.

- `factory/device` `capabilities` and the `factory/device/keyboard` event
  channel (`mobile/device.dart`, d0feb006) are one schema for every
  platform; Android answers the same map (fixtures in
  `app/test/ipad/fixtures/bridge/capabilities_*.json`), no Android-only
  one: `schema_version` 1, `idiom`, `ios_app_on_mac` false,
  `os_version`, `hardware_keyboard` (a physical keyboard attached and not
  hidden, from `Configuration`), and keyboard events
  `{hardware_keyboard: bool}` on change. `idiom` is the truth: `pad` when
  `smallestScreenWidthDp` ≥ 600, else `phone` (Katya's recommendation,
  pending Mike). Layout doesn't follow it on Android: phone or not is
  still the window's width, and any iPad workbench needs its own platform
  gate. Today `loadDeviceCapabilities` asks the channel only on iOS;
  Android reads the fallback until an owner-reviewed gate change lets it
  ask.

## 9. Open points for Mike

- **Home-folder paths in shipped binaries:** fixed for the Mac and iPhone
  by Tomás (edf589a, `--remap-path-prefix=$HOME=~` per target); Android's
  triples get it in the same function. The verifier now refuses a library
  naming a home folder.
- **Private DNS bypass** (§4): a product call, later.
- **Nothing in `app/android/` lands on main until the host exists.**
  Flutter treats an `app/android/` folder as the Android platform being
  there: from then on `flutter pub get` writes Android plugin files into
  it in every checkout. These files stay on `factory/android-native` until
  the generated host, with its `.gitignore`, lands with them.

## 10. Phase 2: native parity (android.md §9)

Each channel answers exactly what the iPhone's does (read from
`ios/Runner` and `macos/Runner`); the Dart contracts are unchanged. Each
adapter's logic is a plain class tested on the JVM, its Android half
tested on the emulator; what a person sees and hears is checked by hand
on a phone, still owed for every item.

| Channel | Android | iPhone's |
|---|---|---|
| `factory/device` `pickAttachments` | `AttachmentPicker.kt`: the menu (Take photo when asked, Choose photos or videos, Choose files, Paste image), the photo picker or `ACTION_OPEN_DOCUMENT`, copies in the cache, ≤ 2 GB each; no storage permission | `Attach` |
| `factory/device` `authenticateOwner` | `OwnerAuth.kt`: `BiometricPrompt` (strong biometrics or the screen lock), the screen lock's confirmation before Android 10 | `OwnerAuth` |
| `factory/device` `saveText` | `TextSave.kt`: the system's save dialog (`ACTION_CREATE_DOCUMENT`), the text written as UTF-8 into the document made, only another app's provider | the iPhone's own save sheet |
| `factory/device` `takePhoto` | `PhotoCapture.kt`: the phone's camera app through `ACTION_IMAGE_CAPTURE` into `CameraFiles` (write grant, one address), GPS tags removed, moved into the Attachments folder | `Attach` |
| `factory/recorder` (+`/events`) | `VoiceRecorder.kt`: `MediaRecorder`, AAC in .m4a, 16 kHz mono, 32 kbps, ten minutes; audio focus; a call or leaving the screen interrupts, keeping the file | `Recorder.swift` |
| `factory/sending` | `SendKeepAlive.kt`: `pending {count, to}` from the send queue. On Android 14+ the first send in flight, while the app shows, starts `SendService` in the foreground (`shortService`, a quiet "Sending…" notification Android shows only past a few seconds), so a cached app's freeze and network cut (seconds after Home on Android 16) don't stall it; none in flight, the engine going, or Android's end after about 3 minutes stops it, and after Android's end none starts again until the sends in flight are done. A send that starts after the person left isn't kept (Android refuses the start); it finishes on return, as before 14. Below 14 nothing changes. Proof: `SendKeepPolicyTest` (JVM), `SendKeepAliveTest` | — |
| `factory/audio` (+`/events`) | `AudioPlayback.kt`: `MediaPlayer`; `play` with `kind` (`voice`, or `file` for a viewer's sound file), `prepare` (a length, without playing), `rate` (0.5–2, 1 for each new file), the old file's `stopped` before a new one plays. A voice message takes transient focus and pauses for a call, unplugged headphones or leaving the screen. A sound file takes full focus, plays on with the screen locked or in another app, and after a call; `SoundSession.kt` shows it in the media controls (a `MediaSession` and its notification, `PlaybackService` in the foreground while it plays, `mediaPlayback`), whose play, pause, ±15 s and seek come back as ordinary events | `AudioPlayer.swift` |
| `claktory/video` | `VideoPlayback.kt`: `MediaPlayer` into a `SurfaceProducer` texture; the file's turn reported as `quarterTurns` unless the texture turns frames itself | `VideoPlayers.swift` |
| `factory/device` `cameraAccess`, `cameraRefusedOnce`, `requestCamera`, `openCameraSettings`, `qrCode`; `claktory/scanner` view | `QrScanner.kt`: Camera2 into a `TextureView`, frames read with ZXing core 3.5.3 (Apache-2.0, Fugo's review; pinned, Maven Central only); the camera open only while the view shows and the app is on screen; frames in memory only, nothing read logged, codes over 4 KB ignored | `Scanner.swift`, `AppDelegate.qrCode` |
| `factory/push`, `factory/notifications` | `PushChannel.kt` and the rest (Notifications, below): Firebase Cloud Messaging's token, the per-Claktory keys sealed in `no_backup/`, pushes opened and shown without Flutter | `Notifications.swift`, `Push.swift` |
| `factory/google` `idToken`, `cancel` | `GoogleSignIn.kt`: Google's page in a Custom Tab with PKCE, the answer to a one-sign-in listener on 127.0.0.1, the code exchanged here and only the ID token returned | `GoogleSignIn.swift` |
| `factory/links`; `factory/device` `webAuth`, `cancelWebAuth` | `WebLinks.kt`: `LinkActivity` takes `claktory[-dev\|-debug]://` links and sign-in redirects on the application id's scheme; a Custom Tab (no library) for the page | Mac `Links`, iPhone `WebAuth` |

- **Permissions** are asked on use, never at launch: `RECORD_AUDIO` and
  `CAMERA`; the camera is an optional feature, so a phone without one
  installs and pairs by pasting. Access answers: `undetermined` while
  Android can still show its question (never asked, or refused once),
  `denied` once it won't (so Settings is the way, §8), `restricted` when
  the phone's administrator turned the camera off (`Permissions.kt`'s
  `PermissionState`, the same for both). Before asking, Android doesn't
  tell "never asked" from "refused for good", and nothing about asking is
  kept on the device: a refusal for good is remembered in memory for the
  process (`Refusals`, so a turned phone's new activity still reads
  `denied`). A no is for good when Android stops explaining after it
  explained before (a second no), or when it came under a second after
  asking (no question showed; its instant no takes ~60 ms); Android's
  question set aside with Back or a tap beside it changes nothing, so it
  stays `undetermined` and the sheet's Before comes back. After a
  permanent no in an earlier run the permission sheet's
  Continue gets Android's instant no, then Declined (ux/permissions.md
  rule 3: one wasted tap, accepted). Open Settings, from the microphone,
  the camera or `factory/device` `openAppSettings`, opens the app's page
  (`ACTION_APPLICATION_DETAILS_SETTINGS`); Android ends the app's process
  when a permission is taken away there, so coming back starts afresh.
  Beside `access`, `refusedOnce` (`factory/recorder`) and
  `cameraRefusedOnce` (`factory/device`) say true after a first no while
  Android will still ask, for This phone's Permissions row (Off, with
  Turn on…; Lucy's ruling in permissions.md §2.1); `access` stays
  `undetermined` then, so the sheet's Continue still asks. Elsewhere the
  methods are missing, which reads as false.
- **Notifications** (`factory/push`, `factory/notifications`;
  `PushChannel.kt`, `PushCore.kt`, `PushStore.kt`, `PushNotifications.kt`,
  `ClaktoryMessagingService.kt`), the iPhone's design (notifications.md,
  `Notifications.swift`, `Push.swift`) through Firebase Cloud Messaging:
  - **Firebase's config isn't in the repository.** The build takes
    google-services.json (one file or several, comma-separated) from
    `-PclaktoryFirebaseConfig=FILE` or `CLAKTORY_FIREBASE_CONFIG`, and
    gives each variant the start values for its application id
    (`google_app_id`, `gcm_defaultSenderId`, `google_api_key`,
    `project_id`, `google_storage_bucket`, as Google's plugin would; no
    plugin, so nothing else in the build changes). Without one Firebase
    doesn't start, `state` says `unavailable` and the app keeps its line
    that this phone gets no notifications yet. `tools/release_apk.sh`
    takes `--firebase JSON` (the vault's FIREBASE_PROD_JSON, on prime),
    refuses to build without it unless `--no-firebase` says so, and checks
    the APK carries Firebase's app id; the device tests use
    `src/androidTest/firebase-test-config.json`, a made-up project.
  - **Nothing reaches Google before the person pairs.**
    `firebase_messaging_auto_init_enabled` and analytics are off in the
    manifest; the token is asked for only while the phone keeps a
    Claktory and notifications are allowed, and goes to Dart as `token`
    {token, platform: "fcm"}. factory/device tells `PushChannel` of the
    connections each time it reads or writes them (`PushTokens.paired`:
    one showing or one saved): the first kept asks (so does every start
    that keeps one, since a token can change), as does allowing
    notifications or coming back with them turned on in Settings. None
    kept any more (the last one removed, Start over) deletes the token
    and Firebase's installation and turns auto-init off again, only on a
    phone that ever asked. Proof: `PushTokenTest`.
    `unavailable` also covers a phone without Google Play services.
  - **Asking** (`ask`, Android 13+): the permission rules above
    (`PermissionState`, `Refusals`), `refusedOnce` beside `permission`.
    Below 13 there's nothing to ask: off is `denied`, and `openSettings`
    opens the app's notification settings.
  - **A push** (`ClaktoryMessagingService` → `PushReceiver`, without
    starting Flutter) is a data message `{c, t, u}` from the push relay.
    `c` is opened with the key kept for each Claktory (AES-256-GCM,
    `nonce ‖ ct ‖ tag`, the backend's vectors in `PushCoreTest`): a
    counter no higher than the last one kept, or one past its time to live
    (five minutes' slack), or one no key opens, shows the generic line
    ("Claktory has something for you"), never its words. The counter and
    the push's digest are kept before it shows. While the app is in front
    nothing shows: the open connection already brought it. `t` arrives
    unsealed, so it's only a group key: letters, digits, `-` and `_`, at
    most 64, never shown and never what a tap opens.
  - **Firebase never shows a notification by itself** (Fugo 50974). A
    message with a notification payload would go straight to the tray in
    its sender's words, so whoever held the relay's FCM credentials could
    put any text on every lock screen under Claktory's name.
    `ClaktoryMessagingService.handleIntent` takes the `gcm.n.*` and
    `gcm.notification.*` keys off before Firebase reads the message, which
    leaves plain data (so the generic line). Play services posting for the
    app, notification delegation (on by default from Android 10 in
    firebase-messaging 26), is off in the manifest, and there's no default
    channel or icon for an auto-shown one. `PushTest` pins it against
    Firebase itself: the same message to Firebase's plain service shows its
    words (the control), to Claktory's only the generic line; and the
    phone has no notification delegate.
  - **Lock screen:** what a push or the app says is `VISIBILITY_PRIVATE`,
    with the generic line as its public version, so Android's "hide
    sensitive content" shows only that.
  - **A tap** opens what the push is about only when its digest is one
    this phone showed (the last 64), so an intent made up by another app
    opens nothing; `MainActivity` is found by `CLEAR_TOP | SINGLE_TOP |
    NEW_TASK` and hands it to Dart as `clicked`, queued until `listen`.
  - **The app's own** (`post`): Android keeps the app connected a while
    behind other apps, and a Claktory pushes only to devices that aren't
    connected, so what Flutter posts always shows, in its kind's channel.
    Its target stays in this process under a random id only the tap
    carries.
  - **The keys** (one 32-byte key per Claktory, its counter and the
    digests shown, beside the relay's handle and token) are one sealed
    file, `no_backup/push-keys.bin` (header `CLPN`, AES-GCM with the
    Keystore key `claktory.push.v1`, the header and application id as
    AAD), the way §5's files are; an unreadable file reads as none, so
    the next registration makes a new key.
  - **Channels:** Needs you, Alerts, Replies, Tests and
    Other, each high importance, so the person can silence one kind in
    Android's Settings.
  - **Firebase's dependency** (`firebase-messaging`, exact version, Google's
    Maven, checksums in the verification file) brings Firebase's common
    parts, Play services' messaging client and Google's data transport,
    which sends nothing unless BigQuery delivery export is turned on (it
    isn't). The debug APK grew by ~38 MB (unshrunk); the arm64 release
    (R8) is 47.7 MB, classes.dex 1.3 MB. Its datastore brings a small
    native library for every ABI, which Flutter's release ABI filters let
    through for 32-bit ARM too: the build now packages only the shipped
    ABIs' libraries (`packaging.jniLibs.excludes`), and check_artifact.py
    refused the 32-bit one before that fix.
- **The pairing page's link**, `https://claktory.com/pair#<the code's
  query>` (factoryd's `PAIR_PAGE`), is an App Link of the release build
  only: `src/prod/AndroidManifest.xml` adds an `autoVerify` filter for that
  host and path to `LinkActivity`, and claktory.com's
  `/.well-known/assetlinks.json` names `com.claktory.app` with the release
  key's certificate SHA-256 (`A4:CF:34:93:…:D4:1E`). Android checks the
  file when the app is installed or updated, so the file must be live
  before the first APK carrying the filter ships. Claktory Dev isn't in the
  file and has no filter, so it never takes the real app's pairing links.
  `PairLinks` takes only https, `claktory.com` exactly (no port, user or
  other subdomain) and the path `/pair`; the code rides in the fragment,
  which Dart reads, and nothing native logs it.
- **An organization's join link**, `https://<label>.claktory.com/join`, is
  an App Link of the release build only too: a filter of its own in
  `src/prod/AndroidManifest.xml` (`*.claktory.com`, the path `/join`), so
  its host and path don't combine with the pairing page's. Android verifies
  a wildcard host against the assetlinks.json at the bare domain, the same
  file as the pairing page's, which needs no change. The wildcard doesn't
  match the bare claktory.com, so its own `/join` (Join an organization's
  form, with no link yet) is a second path on the pairing page's filter.
  `JoinLinks` passes it (https, exactly claktory.com, the path `/join`), and
  otherwise only https, one label of letters,
  digits and hyphens before `.claktory.com`, no port or user, and the path
  `/join`; which labels are an organization's (none of the reserved names)
  and that the rest is exactly right is the app's one check, in Dart
  (`org/join_link.dart`), shared with the iPhone, the Mac and Windows. A
  link it refuses goes back to the browser through `factory/links`'
  `browse`, an intent whose selector is the browser
  (`CATEGORY_APP_BROWSER`), so the App Link can't bring it back.
- **Links** never become Flutter routes (`flutter_deeplinking_enabled`
  false); `LinkActivity` hands each to the one `MainActivity`, found in
  its own task by `CLEAR_TOP | SINGLE_TOP | NEW_TASK`, never a second.
  A sign-in redirect is taken only while a sign-in waits, only on the
  scheme it asked for and, when the opened page had a `state`, only
  carrying it back (compared in constant time), once; a forged one is
  ignored and the sign-in waits on. The service's state and PKCE, checked
  by the backend, are still what make it trusted (Fugo). Neither address
  is logged.
- **Owed on the Dart side** (Doppio binds, each with its file's owner):
  `scanner.dart` (`DeviceCamera._here` and an `AndroidView` for
  `claktory/scanner`), `links.dart` (`AppLinks.listen` on Android),
  `connectors.dart` (`connectInSheet` on Android), the attachments'
  bindings (`apps.dart`, `import_view.dart`), and ZXing's notice through
  `LicenseRegistry.addLicense`.
- **Share** (`factory/device` `share`, `ShareSheet.kt`): text only, as
  the iPhone's contract is (no files, so no FileProvider and no
  permission), through `ACTION_SEND` in the system's chooser. The chooser
  reports the app picked to a receiver only this app can reach (a mutable,
  explicit PendingIntent): true. Back in the app with no pick, after
  600 ms for a late report: false. The chooser's own Copy isn't a pick,
  so it answers false.
- **Tested on the shrunk release too.** `-PclaktoryTestBuildType=release
  -PclaktoryDebugSignedRelease=true` runs the device tests against the R8
  release (`connectedDevReleaseAndroidTest`). Only then does the app also
  get `proguard-test-hooks.pro`: it keeps the app's own classes, Kotlin's
  and `FlutterEngine`'s members for the test APK to call, still renamed.
  The test APK gets `proguard-test-apk.pro` (not shrunk or renamed). The
  release that ships never sees either file. On 01df1870 every test
  passed on the release, 34 run with 2 skipped (the clipboard fixture),
  android36. Each failure along the way was in the test setup, never the
  app: no keep rule and no JNI binding was missing.
- **A screen taken away mid-call** (`RecreationTest`): Android can
  finish the activity while the share sheet, a sign-in's Custom Tab or
  the attach menu covers it. Each call then still answers once, the way a
  plain close does: share false, sign-in null (and the app isn't brought
  back by a Custom Tab it no longer shows), attach an empty list. The
  test finishes the covered activity itself; the developer option "Don't
  keep activities" didn't take on android36. A process killed under
  memory pressure is still owed on a phone.
- **Backup and transfer, proven** (`tools/backup_exclusion_check.sh`,
  android36, LocalTransport, 01df1870). With canaries in `files/`,
  `shared_prefs/` and `no_backup/`: cloud backup refuses Claktory Dev
  outright, and device transfer (which ignores `allowBackup` from
  Android 12) gets an empty archive that the transport rejects. Nothing
  came back from either. The control, the test APK, got its canaries back
  both times. On a phone with Google's transport it's still owed.

## 11. What the Android app touches: the native inventory for Play's Data safety

Facts about the app as built (merged release manifest, prod, 2026-11-22),
for whoever fills in Play's Data safety form and privacy declarations.
It's the native side only: what the backend, the account service
(claktory.com) and the relays keep is theirs to state.

**Permissions** (merged manifest, nothing else added by a library):
`INTERNET` and `ACCESS_NETWORK_STATE` (the private connection, and
watching the network to reconnect); `RECORD_AUDIO` and `CAMERA`, each asked
for when first used (recording a voice message; scanning a pairing code),
never at launch; the camera and the microphone are optional features, so Play offers the app to devices without them (pairing by paste works there). AndroidX adds its own
`DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION`, which only guards the app's own
receivers. `POST_NOTIFICATIONS` (Android 13+), asked for in context, never
at launch; Firebase's library adds `WAKE_LOCK` and
`com.google.android.c2dm.permission.RECEIVE` (receiving pushes through
Google Play services; §10, Notifications). `FOREGROUND_SERVICE` and
`FOREGROUND_SERVICE_MEDIA_PLAYBACK`, granted at install: a sound file the
person plays plays on with the screen locked (§10, `factory/audio`), and
messages the person sent finish sending after they leave (Android 14+, a
short service, which needs no type permission; §10, `factory/sending`). No storage, contacts, location, phone or account
permissions.

**Components:** `MainActivity`, `LinkActivity` (links, the sign-in
redirect and, in the release build, `https://claktory.com/pair` as an App
Link, §10), url_launcher's `WebViewActivity` (unused by the app, from
the plugin), AndroidX's startup provider and profile installer receiver;
`ClaktoryMessagingService` (pushes, not exported) and what Firebase's
library declares with it: `FirebaseInstanceIdReceiver` (exported, but
only to holders of Google's `c2dm.permission.SEND`, which is Play
services), its own messaging service, component discovery service and init
provider, and the data transport's scheduler service and receiver (not
exported); `PlaybackService` (not exported), in the foreground only while
a sound file the person started plays; `SendService` (not exported,
`shortService`), in the foreground only while sends the person started
are in flight, at most about 3 minutes (Android ends it then).
No other background work.

**Libraries with code on the phone:** Flutter's engine and the app's Dart,
the tunnel (Rust: iroh, the app's own code), url_launcher, AndroidX (core,
startup, profile installer, as Flutter brings them) and ZXing core (QR
codes, on the phone only), and Firebase Cloud Messaging with the Google
Play services parts it needs (notifications, §10; started only once the
person allows them, its analytics off). No analytics, advertising, crash
reporting or attribution. Every dependency is checked
against its checksum at build time (§1).

**What each feature does with data:**

| Feature | Data | Where it goes |
|---|---|---|
| Connection | the device's key pair (made on the phone), each Claktory's address | Kept on the phone, encrypted with an Android Keystore key, in `no_backup/` (§5); the public key goes to the person's own Claktory when pairing. Through the tunnel (iroh), end-to-end encrypted, possibly via relays that can't read it. |
| End-to-end messages with people | this person's identity key, this device's key and the local store's key (made by the app on the phone) | Kept on the phone only, encrypted with a Keystore key of their own, in `no_backup/` (§5); never sent, never in a backup or transfer. |
| Sign-in with email (account) | email address, codes | To claktory.com's account service, over HTTPS through the app's Dart. |
| Messages, files, approvals | what the person writes and sends | To the person's own Claktory through the tunnel; nothing kept on the phone but unsent drafts (by the person's decision) and the files they chose, copied to the app's cache for upload and deleted after a day. |
| Attachments | only the photos, videos and files the person picks (system pickers, no storage permission), or the image they paste | Copied into the app's cache, uploaded to their Claktory. |
| Voice messages | a recording made while the person holds record | A file in the app's cache, sent to their Claktory, which transcribes it on its own machine. |
| Sound files | a file's name and where it is, while the person plays it | Shown in the phone's media controls and on its lock screen; given to nothing else. |
| Camera | frames while the pairing screen's scanner shows | In memory only, read for a QR code on the phone; never stored, logged or sent. Only the code's text goes to the app. |
| Notifications | this phone's FCM token (from Google, once the person allows notifications); one key per Claktory (made on the phone) | The token to the person's own Claktory and Claktory's push relay, which sends through Google; the key to the person's own Claktory only, kept on the phone in `no_backup/`, encrypted with a Keystore key. What a notification says is sealed with that key end to end: Google and the relay see only that something came. |
| Clipboard | read only when the person taps Paste or Paste image; written when they tap Copy (Copy code's secret marked sensitive, cleared later if it's still there) | As above. |
| Share sheet | the text the person chose to share | To the app they pick. |
| Sign in with Google, to join an organization | the person's Google account, chosen on Google's page in a Custom Tab | Only Google's ID token (who they are, their email) goes on, to the organization's Claktory; the code's exchange is with Google, the access token is dropped at once, and nothing of the sign-in is kept on the phone. |
| Web sign-in for a service | the service's page, in a Custom Tab (the browser's) | The redirect's code goes to the person's Claktory, which finishes the sign-in. |
| Logs | codes and counts only (§5, §10): never codes, keys, addresses, messages or what a QR code says | logcat on the phone; never sent anywhere. |

**Backup and transfer:** off. `allowBackup="false"`, and the backup and
extraction rules exclude every domain from cloud backup and device
transfer; `tools/backup_exclusion_check.sh` proves it on an emulator with
a control app. A new phone starts unpaired.

**Deleting:** uninstalling removes everything the app kept on the phone,
the Keystore keys included. Deleting the account and the person's own
Claktory's data are the account service's and the backend's (Play's
account deletion gate, android.md §7).

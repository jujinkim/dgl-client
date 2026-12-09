# Third-party notices

This project uses unmodified third-party libraries. Version and checksum records are in the selected Gradle dependency inventory, dependency lock files and `web/package-lock.json`. `licenses/dependencies.json` maps each selected runtime package/version and artifact hash to its versioned POM (including parent POMs), license text, embedded notices and source URLs. `licenses/native-components.json` records native source revisions and notices.

| Component | Version | License / source |
|---|---|---|
| Kotlin, Compose, AndroidX | pinned in Gradle | Apache-2.0; https://github.com/JetBrains/kotlin ; https://github.com/JetBrains/compose-multiplatform ; https://android.googlesource.com/platform/frameworks/support/ |
| SSHJ (reference tests only) | 0.40.0 | Apache-2.0; https://github.com/hierynomus/sshj |
| Bouncy Castle (tests/build tools only) | 1.86 | Bouncy Castle licence (MIT-style); https://www.bouncycastle.org/licence.html |
| JediTerm (JVM reference tests only) | 3.59 | Artifact POM declares LGPL-3.0; https://github.com/JetBrains/jediterm |
| xterm.js | 6.0.0 | MIT; bundled LICENSE-xterm in Android assets; https://github.com/xtermjs/xterm.js |
| JNA | 5.18.1 | LGPL-2.1-or-later or Apache-2.0; https://github.com/java-native-access/jna |
| SLF4J (reference tests only) | 2.0.17 | MIT; https://www.slf4j.org/license.html |
| Apache MINA SSHD | 2.20.0 (tests only) | Apache-2.0; https://github.com/apache/mina-sshd |
| Simple Icons (Claude / OpenAI marks) | 14.15.0 | CC0-1.0; `licenses/simple-icons-LICENSE.md`; https://github.com/simple-icons/simple-icons/tree/14.15.0 |

The current JediTerm upstream README offers Apache-2.0/LGPL-3.0 dual licensing, but the selected 3.59 artifact declares LGPL-3.0. Treat the selected artifact as LGPL-3.0 until its release licensing is independently confirmed. The JVM reference rendering tests use JediTerm.
The original library was not shaded or modified. No restriction on reverse engineering
for debugging modifications to those libraries is imposed by this project.

Corresponding library sources:

- https://packages.jetbrains.team/maven/p/ij/intellij-dependencies/org/jetbrains/jediterm/jediterm-core/3.59/jediterm-core-3.59-sources.jar
- https://packages.jetbrains.team/maven/p/ij/intellij-dependencies/org/jetbrains/jediterm/jediterm-ui/3.59/jediterm-ui-3.59-sources.jar

Android assets include the reviewed runtime notices and license evidence. The terminal assets include the xterm.js license.

The tested replacement build recipe is `licenses/jediterm-rebuild/README.md`. It builds both published 3.59 source JARs using JDK 17, Kotlin 2.4.21 and Gradle 9.7.0, preserving upstream Kotlin module names. It is not a byte-identical upstream build. The library JARs are replaceable; the original app does not shade or modify them.

The Android APK ships JNA 5.18.1 native dispatch (`libjnidispatch.so`); its license and the embedded libffi license are included.

DGL's own code is licensed under Apache-2.0 (see `LICENSE`). Third-party components keep the licenses listed here.

## Rust application dependencies

The Android, macOS, Windows and Linux packages use the versions and checksums in `Cargo.lock`.
`scripts/collect_rust_notices.py` collects registry-provided license texts, Cargo manifests and
`DEPENDENCIES.json` for the packaged targets, including their build dependencies. Android assets,
macOS app resources and the Windows packages (portable ZIP and optional MSIX) contain a
`third-party-rust/` directory. In the Linux AppImage it is under `usr/share/doc/DaGaLi/`.
An empty `licenseFiles` map identifies a crate with only a manifest license declaration.
The full public release license review remains open.

The desktop packages include `desktop/NOTICE` and `desktop/LICENSE-APACHE-GPUI` for the GPUI-derived text input.
The Linux AppImage also includes the runtime license and source record, plus copyright files
for bundled system libraries. [Linux packaging](docs/LINUX.md)

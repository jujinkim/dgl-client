buildscript {
    // Security fixes for AGP's build-only dependencies; never rewrite application graphs.
    configurations.classpath {
        resolutionStrategy.activateDependencyLocking()
        resolutionStrategy.eachDependency {
            when {
                requested.group == "com.google.guava" && requested.name == "guava" -> useVersion("33.7.2-jre")
                requested.group == "org.bouncycastle" && requested.name in setOf("bcprov-jdk18on", "bcpkix-jdk18on", "bcutil-jdk18on") -> useVersion("1.87")
                requested.group == "org.bitbucket.b_c" && requested.name == "jose4j" -> useVersion("0.9.7")
                requested.group == "org.jdom" && requested.name == "jdom2" -> useVersion("2.0.6.1")
                requested.group == "org.apache.commons" && requested.name == "commons-lang3" -> useVersion("3.18.0")
            }
        }
    }
}

plugins {
    kotlin("multiplatform") version "2.4.21" apply false
    kotlin("plugin.compose") version "2.4.21" apply false
    kotlin("plugin.serialization") version "2.4.21" apply false
    id("org.jetbrains.compose") version "1.9.3" apply false
    id("com.android.kotlin.multiplatform.library") version "9.3.3" apply false
    id("com.android.application") version "9.3.3" apply false
    id("com.android.library") version "9.3.3" apply false
}

apply(from = "gradle/dependency-inventory.gradle")

// The last component is SemVer build metadata in Cargo and a dotted revision in the app.
val workspaceManifest = providers.fileContents(layout.projectDirectory.file("Cargo.toml")).asText.get()
val workspacePackage = workspaceManifest.substringAfter("[workspace.package]").substringBefore("\n[")
val appVersion = Regex("""(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+\+[0-9]+)"\s*$""")
    .find(workspacePackage)?.groupValues?.get(1)?.replace('+', '.')
    ?: error("Cargo.toml must declare major.minor.patch+revision")
extra["appVersion"] = appVersion
val (major, minor, patch, revision) = appVersion.split('.').map { it.toLong() }
require(major in 0..99 && minor in 0..99 && patch in 0..99 && revision in 0..99999) {
    "Expected major/minor/patch in 0..99 and revision in 0..99999, got $appVersion"
}
val androidVersionCode = ((major * 100 + minor) * 100 + patch) * 100_000 + revision
require(androidVersionCode in 1L..2_100_000_000L) {
    "versionCode $androidVersionCode for $appVersion is outside Google Play's supported range"
}
extra["androidVersionCode"] = androidVersionCode.toInt()

subprojects {
    // Lint and the Android test host resolve their own tooling classpaths.
    configurations.matching {
        it.name == "androidLintTool" || it.name.startsWith("unified-test-platform-")
    }.configureEach {
        resolutionStrategy.eachDependency {
            when {
                requested.group == "io.netty" -> useVersion("4.1.142.Final")
                requested.group == "com.google.guava" && requested.name == "guava" -> useVersion("33.7.2-jre")
                requested.group == "org.bouncycastle" && requested.name in setOf("bcprov-jdk18on", "bcpkix-jdk18on", "bcutil-jdk18on") -> useVersion("1.87")
                requested.group == "org.apache.commons" && requested.name == "commons-lang3" -> useVersion("3.18.0")
                requested.group == "org.apache.httpcomponents" && requested.name == "httpclient" -> useVersion("4.5.14")
            }
        }
    }
}

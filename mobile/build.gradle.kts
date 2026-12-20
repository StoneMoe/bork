import com.android.build.api.dsl.ApplicationExtension
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    kotlin("multiplatform") version "2.2.21"
    kotlin("plugin.serialization") version "2.2.21"
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.21"
    id("org.jetbrains.compose") version "1.9.3"
    id("com.android.application") version "8.11.1" apply false
}

val ios = providers.gradleProperty("platform").orNull == "ios"
val direct = providers.environmentVariable("BORK_ANDROID_DIRECT").orNull == "1"
if (!ios) {
    apply(plugin = "com.android.application")
    val icon = tasks.register<Copy>("copyAppIcon") {
        from("../assets/brand/appicon.png")
        into(layout.buildDirectory.dir("generated/brand/mipmap-nodpi"))
    }
    extensions.configure<ApplicationExtension> {
        namespace = "moe.iii.bork"
        buildFeatures.buildConfig = true
        compileSdk = 36
        ndkVersion = "28.2.13676358"
        defaultConfig {
            applicationId = "moe.iii.bork"
            minSdk = 26
            targetSdk = 36
            versionCode = providers.environmentVariable("BUNDLE_VERSION").orNull?.toInt() ?: 1
            versionName = providers.environmentVariable("BORK_VERSION").orNull ?: "dev"
            val abis = providers.environmentVariable("ANDROID_ABIS").getOrElse("arm64-v8a x86_64")
            ndk.abiFilters.addAll(abis.trim().split(Regex("\\s+")))
        }
        compileOptions {
            sourceCompatibility = JavaVersion.VERSION_17
            targetCompatibility = JavaVersion.VERSION_17
        }
        sourceSets.getByName("main") {
            jniLibs.srcDir("../build/jniLibs")
            res.srcDir(layout.buildDirectory.dir("generated/brand"))
        }
        if (direct) {
            sourceSets.getByName("release").manifest.srcFile("src/direct/AndroidManifest.xml")
        }
    }
    tasks.named("preBuild").configure { dependsOn(icon) }
}

kotlin {
    if (ios) {
        listOf(iosArm64(), iosSimulatorArm64()).forEach {
            it.binaries.framework {
                baseName = "BorkUI"
                isStatic = true
            }
        }
    } else {
        androidTarget { compilerOptions.jvmTarget.set(JvmTarget.JVM_17) }
    }

    sourceSets {
        commonMain.dependencies {
            implementation(compose.runtime)
            implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.9.0")
            implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.10.2")
        }
        if (!ios) {
            val androidMain by getting {
                kotlin.srcDir("../build/bindings/moe")
                kotlin.srcDir(if (direct) "src/direct/kotlin" else "src/managed/kotlin")
                dependencies {
                    implementation(compose.foundation)
                    implementation("org.jetbrains.compose.material3:material3:1.9.0")
                    implementation("androidx.activity:activity-compose:1.11.0")
                    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
                    implementation("net.java.dev.jna:jna:5.18.1@aar")
                    // 平台证书验证器的 Java 类和 Cargo 中的 JNI 调用必须同版。
                    val lock = file("../Cargo.lock").readText()
                    val verifier = lock.substringAfter("name = \"rustls-platform-verifier-android\"")
                        .substringAfter("version = \"").substringBefore('"')
                    implementation("org.rustls:rustls-platform-verifier:$verifier")
                }
            }
        }
    }
}

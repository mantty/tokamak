plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.tokamak.plugins.files"
    compileSdk = 35
    defaultConfig {
        minSdk = 31
    }
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    implementation(project(":tokamak-plugin"))
    implementation("androidx.core:core:1.13.1")
}

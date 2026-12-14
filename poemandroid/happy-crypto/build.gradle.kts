// Happy 的加密层(MIT, Happy Coder Contributors),纯 JVM,不含 Android 依赖。
plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
}

kotlin { jvmToolchain(17) }

dependencies {
    api(libs.kotlinx.serialization.json)
    implementation(libs.bouncycastle.prov)
    testImplementation(libs.junit)
}

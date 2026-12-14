// Happy Protocol V2 的链接层(MIT, Happy Coder Contributors):配对、Tailcat/HTTPS 传输、Agent 客户端。
// 纯 JVM,不含 Android 依赖。
plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
}

kotlin { jvmToolchain(17) }

dependencies {
    api(project(":happy-crypto"))
    api(libs.kotlinx.serialization.json)
    api(libs.kotlinx.coroutines.core)
    api(libs.okhttp)
    api(libs.tailcat)
    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.okhttp.mockwebserver)
}

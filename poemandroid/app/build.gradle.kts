import java.io.File
import java.security.MessageDigest
import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
    // 插件 manifest/注册表用 kotlinx.serialization(依赖已经在 libs 里,core 也在用)
    alias(libs.plugins.kotlin.serialization)
}

// 关于页上的构建编号:当前提交的短哈希;没有 git(如从源码包编译)时写 dev
val gitHash: String = runCatching {
    providers.exec { commandLine("git", "rev-parse", "--short=7", "HEAD") }.standardOutput.asText.get().trim()
}.getOrNull()?.takeIf { it.isNotEmpty() } ?: "dev"
// Optional owner/repository for Poem releases (for example: owner/poem). Never poll Mika releases
// as a fallback: those APKs have a different Android package identity and signing key.
val poemReleaseRepository = providers.gradleProperty("poemReleaseRepository").orNull
    ?.trim()?.takeIf { it.matches(Regex("[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")) }.orEmpty()
val poemUpdateBaseUrl = providers.gradleProperty("poemUpdateBaseUrl").orElse("https://www.poemai.top:27197").get().trimEnd('/')
require(poemUpdateBaseUrl.matches(Regex("https?://[A-Za-z0-9.:-]+"))) { "poemUpdateBaseUrl must be an HTTP(S) origin" }
val poemUpdateChannel = providers.gradleProperty("poemUpdateChannel").orElse("stable").get()
require(poemUpdateChannel in listOf("stable", "beta"))

// Prebuilt Poem native code must match the source and recorded artifact, even without an NDK.
val verifyPoemrunArtifact by tasks.registering {
    group = "verification"
    val names = listOf("poemrun", "poemfs")
    names.forEach { name -> inputs.files(file("src/main/cpp/$name/$name.c"),
        file("src/main/jniLibs/arm64-v8a/lib$name.so"), rootProject.file("tools/sandbox/$name.properties")) }
    doLast {
        fun sha256(f: File) = MessageDigest.getInstance("SHA-256")
            .digest(f.readBytes()).joinToString("") { "%02x".format(it.toInt() and 255) }
        names.forEach { name ->
            val recorded = Properties().apply { rootProject.file("tools/sandbox/$name.properties").inputStream().use { load(it) } }
            check(recorded.getProperty("source.sha256") == sha256(file("src/main/cpp/$name/$name.c")) &&
                recorded.getProperty("artifact.sha256") == sha256(file("src/main/jniLibs/arm64-v8a/lib$name.so"))) {
                "Poem native $name is stale. Rebuild with tools/sandbox/build-$name.ps1 (Windows) or tools/sandbox/build-native.sh."
            }
        }
    }
}

tasks.named("preBuild") { dependsOn(verifyPoemrunArtifact) }

// Reuse the exact host assertions with Android's actual file gate; no generated assertion edits.
val fileGateDeviceContractSources = listOf(
    "jensen/poem/cap/web/WebDownloadsTest.kt",
    "jensen/poem/cap/web/UploadStagingTest.kt",
    "jensen/poem/cap/sandbox/TaskAttachmentImportTest.kt",
    "jensen/poem/cap/sandbox/SandboxUsageReaderTest.kt",
    "jensen/poem/cap/sandbox/RootfsInstallerTest.kt",
    "jensen/poem/cap/sandbox/SkillsSyncTest.kt",
    "jensen/poem/cap/sandbox/ProcRunnerArgsTest.kt",
    "jensen/poem/cap/sandbox/AndroidSandboxRunTest.kt",
    "jensen/poem/wechat/WechatImageFilesTest.kt",
    "jensen/poem/wechat/WechatImageChannelTest.kt",
)
val fileGateDeviceContractsDir = layout.buildDirectory.dir("generated/file-gate-device-contracts")
val stageFileGateDeviceContracts by tasks.registering(Sync::class) {
    from(file("src/test/java")) { include(fileGateDeviceContractSources) }
    from(rootProject.file("core/src/test/kotlin")) {
        include("jensen/poem/core/cap/sandbox/RootfsExtractorTest.kt")
        include("jensen/poem/core/workspace/SandboxPathsTest.kt")
    }
    into(fileGateDeviceContractsDir)
}
tasks.matching { it.name == "preDebugAndroidTestBuild" }.configureEach {
    dependsOn(stageFileGateDeviceContracts)
}

android {
    namespace = "jensen.poem"
    compileSdk = 36

    defaultConfig {
        // Poem is a separate application from Mika; its Android package identity is jensen.poem.
        applicationId = "jensen.poem"
        minSdk = 29
        targetSdk = 35
        versionCode = 45
        versionName = "0.1.44"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        buildConfigField("String", "GIT_HASH", "\"$gitHash\"")
        buildConfigField("String", "POEM_RELEASE_REPOSITORY", "\"$poemReleaseRepository\"")
        buildConfigField("String", "POEM_UPDATE_BASE_URL", "\"$poemUpdateBaseUrl\"")
        buildConfigField("String", "POEM_UPDATE_CHANNEL", "\"$poemUpdateChannel\"")
        // 关于页版本号后的 Beta 标记;出正式版时改成 false
        buildConfigField("boolean", "BETA", "true")
        buildConfigField("boolean", "ADB_LOGS", "false")
    }

    // 沙箱程序只有 arm64 版本(jniLibs/arm64-v8a);APK 不限 ABI,别的设备照常安装、显示「此设备不支持沙箱」。
    // 沙箱程序要从 nativeLibraryDir 直接执行,安装时必须解到磁盘
    packaging { jniLibs { useLegacyPackaging = true } }

    // 发布用的包(perf、release)按架构再出一份:除了全架构包,另出只带 arm64-v8a 原生库的小包。
    // 两个包代码、资源、版本号、签名都一样,只差 lib/ 下的其他架构;各自是完整 APK,不是一起安装的拆分包。
    // 产物:app-universal-<类型>.apk、app-arm64-v8a-<类型>.apk。拆分对所有构建类型生效,
    // 所以只在这次构建要出 perf/release 包时打开,单独构建调试包时产物仍是 app-debug.apk。
    splits {
        abi {
            // 调试包默认不拆分(CI 等依赖 app-debug.apk);传 -PsplitDebugAbi 时 assembleDebug 也出 arm64 + 通用两个包
            val splitDebug = gradle.startParameter.projectProperties.containsKey("splitDebugAbi")
            isEnable = gradle.startParameter.taskNames.any { task ->
                val name = task.substringAfterLast(':')
                name.matches(Regex("(?i)(assemble|bundle)(perf|release)(universal|arm64v8a)?")) ||
                    (splitDebug && name.matches(Regex("(?i)assembleDebug")))
            }
            reset()
            include("arm64-v8a")
            isUniversalApk = true
        }
    }
    // 自带的运行环境(assets/runtime/rootfs.tar.xz,tools/sandbox/build-runtime.py 生成)已是 xz,不再压一遍
    androidResources { noCompress += listOf("xz", "onnx") }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    // 评测任务集(仓库根目录 eval/tasks)打进测试包的 assets,真机评测跑器从那里读题
    sourceSets.getByName("androidTest").assets.srcDir(rootProject.file("eval/tasks"))
    sourceSets.getByName("androidTest").java.srcDir(fileGateDeviceContractsDir)

    buildTypes {
        getByName("release") {
            // R8 收缩、混淆并去掉无用资源;反射、JNI、AIDL、app_process 入口的保留规则见 proguard-rules.pro。
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            val keystorePath = providers.environmentVariable("POEM_ANDROID_KEYSTORE").orNull
            val keyAlias = providers.environmentVariable("POEM_ANDROID_KEY_ALIAS").orNull
            val storePassword = providers.environmentVariable("POEM_ANDROID_KEYSTORE_PASSWORD").orNull
            val keyPassword = providers.environmentVariable("POEM_ANDROID_KEY_PASSWORD").orNull
            if (!keystorePath.isNullOrBlank() && !keyAlias.isNullOrBlank()
                && !storePassword.isNullOrBlank() && !keyPassword.isNullOrBlank()) {
                signingConfig = signingConfigs.create("poemRelease") {
                    storeFile = file(keystorePath)
                    this.keyAlias = keyAlias
                    this.storePassword = storePassword
                    this.keyPassword = keyPassword
                }
            }
        }
        // 真机验收时并排安装,保留发行版和用户数据;默认构建标识不变。
        if (providers.gradleProperty("devInstall").isPresent) getByName("debug") {
            applicationIdSuffix = ".dev"
            resValue("string", "app_name", "Poem Voice Edition")
        }
        // 看流畅度用的包:和发布版一样不可调试(调试包不做预先编译,界面慢好几倍,手感不作数),
        // 用本机调试签名,能直接覆盖调试包、保留数据;可被性能工具采样。./gradlew :app:assemblePerf
        create("perf") {
            initWith(getByName("release"))
            signingConfig = signingConfigs.getByName("debug")
            isProfileable = true
            matchingFallbacks += "release"
            // 真机比较滑动手感也用优化包,仍覆盖 .dev 测试版并保留它的数据。
            if (providers.gradleProperty("devInstall").isPresent) {
                applicationIdSuffix = ".dev"
                resValue("string", "app_name", "Poem Voice Edition")
            }
        }
        // 本地日志检查包：并排安装，允许 adb run-as，首次启动即记录详细 Trace。
        create("logs") {
            initWith(getByName("perf"))
            applicationIdSuffix = ".logs"
            versionNameSuffix = "-logs"
            isDebuggable = true
            isProfileable = false
            resValue("string", "app_name", "Poem Logs")
            buildConfigField("boolean", "ADB_LOGS", "true")
            matchingFallbacks += "release"
        }
    }

    buildFeatures {
        compose = true
        aidl = true
        buildConfig = true
    }
}

val publishingReleaseRequested = gradle.startParameter.taskNames.any {
    it.substringAfterLast(':').matches(Regex("(?i)(assemble|bundle|package)(universal|arm64v8a)?release"))
}
if (publishingReleaseRequested) {
    val requiredSigningValues = listOf("POEM_ANDROID_KEYSTORE", "POEM_ANDROID_KEY_ALIAS",
        "POEM_ANDROID_KEYSTORE_PASSWORD", "POEM_ANDROID_KEY_PASSWORD")
    val missing = requiredSigningValues.filter { providers.environmentVariable(it).orNull.isNullOrBlank() }
    check(missing.isEmpty()) {
        "Refusing to build a distributable APK without the original private release signing key. Set: ${missing.joinToString()}"
    }
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    implementation(files("libs/sherpa-onnx-2.0.1.aar"))
    implementation(project(":core"))
    // Poem's computer-side chat and Happy Protocol V2 transport remain separate JVM modules.
    implementation(project(":happy-link"))
    implementation(project(":happy-crypto"))
    implementation(libs.protobuf.lite)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.window)
    implementation(libs.androidx.webkit)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.okhttp)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.xz)
    implementation(libs.commonmark)
    implementation(libs.commonmark.ext.gfm.tables)
    implementation(libs.commonmark.ext.gfm.strikethrough)
    // 两种识别模型都随 APK 安装；首次使用不依赖 Play 服务下载。
    implementation(libs.mlkit.text.recognition)
    implementation(libs.mlkit.text.recognition.chinese)
    // 微信绑定二维码只在本机编码，不调用在线图片服务。
    implementation(libs.zxing.core)
    implementation(libs.shizuku.api)
    implementation(libs.shizuku.provider)

    testImplementation(libs.junit)
    testImplementation(libs.commons.compress)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.okhttp.mockwebserver)
    // 沙箱路径契约(core 的 testFixtures):AndroidSandbox 在 JVM 与真机上都跑同一套
    testImplementation(testFixtures(project(":core")))
    androidTestImplementation(testFixtures(project(":core")))

    androidTestImplementation(platform(libs.compose.bom))
    androidTestImplementation(libs.compose.ui.test.junit4)
    // Older transitive Espresso reflects on InputManager.getInstance(), removed on newer devices.
    androidTestImplementation(libs.androidx.test.espresso)
    debugImplementation(libs.compose.ui.test.manifest)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.ext.junit)
    // Compose BOM 的旧传递版本在 Android 17 上调用已移除的 InputManager.getInstance。
    androidTestImplementation(libs.androidx.test.espresso)
    androidTestImplementation(libs.okhttp.mockwebserver)
    androidTestImplementation(libs.commons.compress)
    androidTestImplementation(libs.junit)
}

// LicensesTest 读仓库的 licenses/THIRD_PARTY_NOTICES.md:让它参与测试的增量判断
tasks.withType<Test>().configureEach {
    inputs.file(rootProject.file("licenses/THIRD_PARTY_NOTICES.md")).withPropertyName("thirdPartyNotices")
}

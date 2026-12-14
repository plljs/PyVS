pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        // tailcat-kotlin 没有公开发布,由 Happy 的 tools/tailcat/build.sh 构建到 vendor/maven
        maven(file("vendor/maven")) {
            content { includeGroup("io.tailcat") }
        }
    }
}
rootProject.name = "Poem"
include(":core", ":app", ":happy-crypto", ":happy-link")

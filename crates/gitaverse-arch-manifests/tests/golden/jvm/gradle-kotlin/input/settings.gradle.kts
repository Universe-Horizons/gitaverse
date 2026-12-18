pluginManagement {
    repositories {
        google()
        gradlePluginPortal()
    }
}

rootProject.name = "notes"

include(
    ":app",
    ":server",
    ":core",
)
// include(":legacy")

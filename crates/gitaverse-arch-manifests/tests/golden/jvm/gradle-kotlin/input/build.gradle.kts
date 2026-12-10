plugins {
    id("com.android.application") version "8.4.1" apply false
    kotlin("jvm") version "2.0.0" apply false
}

subprojects {
    dependencies {
        // Applies to every project, not to the root.
        "implementation"("org.slf4j:slf4j-api:2.0.13")
    }
}

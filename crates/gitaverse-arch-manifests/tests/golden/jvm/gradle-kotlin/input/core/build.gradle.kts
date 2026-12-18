plugins {
    `java-library`
    kotlin("jvm")
}

dependencies {
    api("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.0")
    constraints {
        implementation("com.squareup.okio:okio:3.9.0")
    }
}

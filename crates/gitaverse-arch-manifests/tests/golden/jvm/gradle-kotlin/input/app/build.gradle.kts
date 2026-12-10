plugins {
    id("com.android.application")
    kotlin("android")
    kotlin("kapt")
}

android {
    namespace = "com.acme.notes"
    defaultConfig {
        buildConfigField("String", "SYNC_ENV", "\"placeholder-value\"")
    }
}

dependencies {
    implementation(project(":core"))
    implementation("com.google.firebase:firebase-messaging:24.0.0")
    implementation(libs.androidx.core)
    kapt("com.google.dagger:dagger-compiler:2.51.1")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.1")
}

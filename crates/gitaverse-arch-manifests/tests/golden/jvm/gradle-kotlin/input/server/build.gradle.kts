plugins {
    kotlin("jvm")
    application
}

application {
    mainClass.set("com.acme.notes.server.MainKt")
}

dependencies {
    implementation(project(":core"))
    implementation("io.ktor:ktor-server-netty:2.3.11")
    implementation("io.ktor:ktor-server-content-negotiation:2.3.11")
    implementation("org.jetbrains.exposed:exposed-jdbc:0.51.1")
    runtimeOnly("org.postgresql:postgresql:42.7.3")
    testImplementation(kotlin("test"))
}

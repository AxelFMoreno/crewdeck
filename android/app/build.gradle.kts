plugins { id("com.android.application") }

// Crewdeck para Android (Plan de la fase 5, «Android, parte 1»): el teléfono o la tablet como agente de equipo,
// vigilante y monitor. Java sin más dependencias que wireguard-android (modo VPN, encargo 68c; decisión del proyecto).
android {
    namespace = "app.crewdeck"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    defaultConfig {
        applicationId = "app.crewdeck"
        minSdk = 28
        targetSdk = 36
        versionCode = 15
        versionName = "1.1.0"
        // El motor de apps (PRoot): teléfonos de 64 bits y emulador.
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        externalNativeBuild { cmake { targets += listOf("proot", "proot-loader") } }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    externalNativeBuild { cmake { path = file("src/main/cpp/CMakeLists.txt"); version = "3.22.1" } }
    // Extraídos al instalar: Android solo deja lanzar programas desde la carpeta de bibliotecas de la app.
    packaging { jniLibs { useLegacyPackaging = true } }
    buildTypes { release { isMinifyEnabled = false } }
    lint { abortOnError = false; checkReleaseBuilds = false }
    // Textos en inglés: el mismo diccionario que la web y el núcleo (web/idiomas/*.json), copiado a los assets.
    sourceSets["main"].assets.srcDir(layout.buildDirectory.get().asFile.resolve("generated/idiomas"))
}

val copiarIdiomas by tasks.registering(Copy::class) {
    from(rootProject.file("../web/idiomas")) { include("*.json") }
    into(layout.buildDirectory.dir("generated/idiomas/idiomas"))
}
tasks.named("preBuild") { dependsOn(copiarIdiomas) }

dependencies {
    // WireGuard oficial (Apache-2.0): VpnService y wireguard-go dentro. Versión fijada.
    implementation("com.wireguard.android:tunnel:1.0.20230706")
    // Escanear el QR de vinculación dentro de la app (ZXing, Apache-2.0; sin Google Play). Versión fijada.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("androidx.core:core:1.13.1")
}

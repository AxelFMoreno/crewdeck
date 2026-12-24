plugins { id("com.android.application") }

// Crewdeck Monitor: solo el monitor, para tablets viejas (Android 4.4 en adelante; hecha para la Samsung Tab E
// SM-T560, 1280×800). Nace del código de Rack. Java + vistas de Android; la única dependencia es Conscrypt
// (Apache-2.0), porque Android 4.4 no trae los cifrados TLS 1.2 con GCM que exige el servidor de Crewdeck.
android {
    namespace = "app.crewdeck.monitor"
    compileSdk = 36
    defaultConfig {
        applicationId = "app.crewdeck.monitor"
        minSdk = 19
        targetSdk = 36
        versionCode = 2
        versionName = "1.0.0"
        ndk { abiFilters += listOf("armeabi-v7a", "arm64-v8a", "x86_64") }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildTypes { release { isMinifyEnabled = false } }
    lint { abortOnError = false; checkReleaseBuilds = false }
}

dependencies {
    // TLS 1.2/1.3 con AES-GCM y ChaCha20 en Android 4.4. Versión fijada.
    implementation("org.conscrypt:conscrypt-android:2.5.3")
}

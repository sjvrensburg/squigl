// Squigl's phone side: the camera as H.264 to a computer over a USB accessory
// link. Platform APIs only (AGP 9 compiles Kotlin itself): the app ships no
// library, and the tests need only JUnit and a real org.json.
plugins {
  alias(libs.plugins.android.application)
}

android {
  namespace = "io.github.sjvrensburg.squigl"
  compileSdk = 36
  defaultConfig {
    applicationId = "io.github.sjvrensburg.squigl"
    // Android 11: the camera's zoom ratio (CONTROL_ZOOM_RATIO) and the camera
    // kind of foreground service.
    minSdk = 30
    targetSdk = 36
    versionCode = 1
    versionName = "0.11.0"
  }
  // A release is signed with the project's key when the build is given one (the
  // release workflow, from repository secrets); without it there is no release
  // build to install, only the debug one.
  val keystore: String? = System.getenv("SQUIGL_KEYSTORE")
  signingConfigs {
    if (keystore != null) {
      create("release") {
        storeFile = file(keystore)
        storePassword = System.getenv("SQUIGL_KEYSTORE_PASSWORD")
        keyAlias = System.getenv("SQUIGL_KEY_ALIAS")
        keyPassword = System.getenv("SQUIGL_KEY_PASSWORD")
      }
    }
  }
  buildTypes {
    release {
      isMinifyEnabled = false
      signingConfig = signingConfigs.findByName("release")
    }
  }
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
  testOptions {
    unitTests.all {
      // The messages both halves are tested against (squigl-core's wire.rs).
      it.systemProperty(
        "squigl.messages",
        rootProject.file("../crates/squigl-core/testdata/accessory/messages.txt").path,
      )
    }
  }
}

dependencies {
  testImplementation(libs.junit)
  testImplementation(libs.json)
}

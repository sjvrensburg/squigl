// The S9 spike's phone side: camera -> H.264 -> USB accessory. Platform APIs only
// (AGP 9 compiles Kotlin itself), so there is nothing to resolve but the plugin.
plugins {
  alias(libs.plugins.android.application)
}

android {
  namespace = "io.github.sjvrensburg.squigl.spike"
  compileSdk = 36
  defaultConfig {
    applicationId = "io.github.sjvrensburg.squigl.spike"
    minSdk = 31
    targetSdk = 36
    versionCode = 1
    versionName = "0.1"
  }
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
}

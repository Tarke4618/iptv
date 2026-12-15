"""Apply Media3 integration after `cargo tauri android init` regenerates the app."""
from pathlib import Path
import shutil

here = Path(__file__).resolve().parent
app = here.parent / "gen/android/app"
src = app / "src/main"
plugin = src / "java/io/github/tarke4618/iptv/PlayerPlugin.kt"
plugin.parent.mkdir(parents=True, exist_ok=True)
shutil.copyfile(here / plugin.name, plugin)
gradle = app / "build.gradle.kts"
text = gradle.read_text()
if "androidx.media3:" not in text:
    dependencies = "".join(f'\n    implementation("androidx.media3:media3-{lib}:1.11.1")'
                           for lib in ("exoplayer", "exoplayer-hls", "ui"))
    text = text.replace("dependencies {", "dependencies {" + dependencies, 1)
    text = text.replace('manifestPlaceholders["usesCleartextTraffic"] = "false"',
                        'manifestPlaceholders["usesCleartextTraffic"] = "true"')
    assert "media3-exoplayer-hls" in text
    gradle.write_text(text)
manifest = src / "AndroidManifest.xml"
text = manifest.read_text()
if ".PlayerActivity" not in text:
    text = text.replace("</application>", """    <activity
            android:name=".PlayerActivity"
            android:exported="false"
            android:theme="@android:style/Theme.Material.NoActionBar.Fullscreen"
            android:supportsPictureInPicture="true"
            android:configChanges="screenSize|smallestScreenSize|screenLayout|orientation|keyboardHidden"/>
    </application>""")
    assert ".PlayerActivity" in text
    manifest.write_text(text)
(app / "player.pro").write_text("-keep class io.github.tarke4618.iptv.PlayerPlugin { *; }\n")

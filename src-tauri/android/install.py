"""Apply Media3 integration after `cargo tauri android init` regenerates the app."""
from pathlib import Path
import shutil

here = Path(__file__).resolve().parent
app = here.parent / "gen/android/app"
src = app / "src/main"
plugin = src / "java/io/github/tarke4618/iptv/PlayerPlugin.kt"
plugin.parent.mkdir(parents=True, exist_ok=True)
shutil.copyfile(here / plugin.name, plugin)
shutil.copyfile(here / "Mp2Renderers.java", plugin.parent / "Mp2Renderers.java")
banner = src / "res/drawable-xhdpi/tv_banner.png"
banner.parent.mkdir(parents=True, exist_ok=True)
shutil.copyfile(here / banner.name, banner)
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
if "android.permission.REQUEST_INSTALL_PACKAGES" not in text:
    text = text.replace("<application", """<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES"/>
    <application""", 1)
if ".UpdateProvider" not in text:
    text = text.replace("</application>", """    <provider
            android:name=".UpdateProvider"
            android:authorities="${applicationId}.updates"
            android:exported="false"
            android:grantUriPermissions="true">
            <meta-data android:name="android.support.FILE_PROVIDER_PATHS"
                       android:resource="@xml/update_paths" />
        </provider>
    </application>""")
paths = src / "res/xml/update_paths.xml"
paths.parent.mkdir(parents=True, exist_ok=True)
paths.write_text('<paths><cache-path name="updates" path="updates/"/></paths>\n')
for feature in ("android.hardware.touchscreen", "android.software.leanback"):
    if feature not in text:
        text = text.replace("<application", f'<uses-feature android:name="{feature}" android:required="false"/>\n    <application', 1)
if "android:banner=" not in text:
    text = text.replace("<application", '<application android:banner="@drawable/tv_banner"', 1)
if "android.permission.ACCESS_NETWORK_STATE" not in text:
    text = text.replace("<application", """<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE"/>
    <application""", 1)
if "android.intent.category.LEANBACK_LAUNCHER" not in text:
    launcher = '<category android:name="android.intent.category.LAUNCHER"'
    text = text.replace(launcher, '<category android:name="android.intent.category.LEANBACK_LAUNCHER" />\n                ' + launcher, 1)
if ".PlayerActivity" not in text:
    text = text.replace("</application>", """    <activity
            android:name=".PlayerActivity"
            android:exported="false"
            android:theme="@android:style/Theme.Material.NoActionBar.Fullscreen"
            android:supportsPictureInPicture="true"
            android:configChanges="screenSize|smallestScreenSize|screenLayout|orientation|keyboardHidden"/>
    </application>""")
    assert ".PlayerActivity" in text
activity = 'android:name=".PlayerActivity"'
if 'android:screenOrientation=' not in text.split(activity, 1)[1].split(">", 1)[0]:
    text = text.replace(activity, activity + '\n            android:screenOrientation="sensorLandscape"', 1)
manifest.write_text(text)
(app / "player.pro").write_text("-keep class io.github.tarke4618.iptv.PlayerPlugin { *; }\n"
                                "-keep class io.github.tarke4618.iptv.Mp2Decoder { *; }\n")

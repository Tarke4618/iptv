package io.github.tarke4618.iptv

import android.app.Activity
import android.app.AlertDialog
import android.app.PictureInPictureParams
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.speech.RecognizerIntent
import android.text.TextUtils
import android.util.Rational
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.result.ActivityResult
import androidx.core.content.FileProvider
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import java.io.File
import kotlin.math.min
import kotlin.math.roundToInt

class UpdateProvider : FileProvider()

@TauriPlugin
class PlayerPlugin(private val host: Activity) : Plugin(host) {
    @Suppress("DEPRECATION")
    @Command
    fun installUpdate(invoke: Invoke) {
        try {
            val apk = File(host.cacheDir, "updates/update.apk")
            val pm = host.packageManager
            val installed = pm.getPackageInfo(host.packageName, PackageManager.GET_SIGNATURES)
            val next = pm.getPackageArchiveInfo(apk.absolutePath, PackageManager.GET_SIGNATURES)
            require(next != null && next.packageName == host.packageName &&
                next.versionCode > installed.versionCode && !next.signatures.isNullOrEmpty() &&
                next.signatures.contentEquals(installed.signatures)) {
                "This package cannot upgrade the installed app."
            }
            val uri = FileProvider.getUriForFile(host, "${host.packageName}.updates", apk)
            val installer = Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            host.runOnUiThread {
                try {
                    host.startActivity(installer)
                    invoke.resolve()
                } catch (e: Exception) {
                    invoke.reject("No package installer available on this device", e)
                }
            }
        } catch (e: Exception) {
            invoke.reject("Could not verify the Android update", e)
        }
    }

    @Command
    fun listen(invoke: Invoke) {
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_PROMPT, "Search channels and shows")
        host.runOnUiThread {
            try {
                startActivityForResult(invoke, intent, "speechResult")
            } catch (e: Exception) {
                invoke.reject("Speech recognition unavailable", e)
            }
        }
    }

    @ActivityCallback
    fun speechResult(invoke: Invoke, result: ActivityResult) {
        val words = result.data?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)?.firstOrNull()
        invoke.resolve(JSObject().apply { put("text", words.orEmpty()) })
    }

    @Command
    fun play(invoke: Invoke) {
        val args = invoke.getRawArgs()
        host.runOnUiThread {
            try {
                host.startActivity(Intent(host, PlayerActivity::class.java).putExtra("channel", args))
                invoke.resolve()
            } catch (e: Exception) {
                invoke.reject("Could not open video", e)
            }
        }
    }
}

@UnstableApi
class PlayerActivity : Activity(), Player.Listener {
    private lateinit var streams: JSONArray
    private lateinit var view: PlayerView
    private lateinit var bar: LinearLayout
    private lateinit var label: TextView
    private lateinit var status: TextView
    private lateinit var audioButton: Button
    private lateinit var fitButton: Button
    private val fitNames = listOf("Smart", "Fit", "Fill")
    private var fit = 0
    private var aspect = 0f
    private var audioDialog: AlertDialog? = null
    private lateinit var stationName: String
    private var player: ExoPlayer? = null
    private var index = 0
    private var low = false
    private var languages = emptyArray<String>()
    private var requireDub = false
    private var selectedLanguage = false
    private val handler = Handler(Looper.getMainLooper())
    private val history by lazy { getSharedPreferences("tune", MODE_PRIVATE) }
    private lateinit var network: String
    private var startedAt = 0L
    private var lastProgress = 0L
    private var lastPosition = -1L
    private var playing = false
    private var videoReady = false
    private val failed = Runnable {
        if (player?.playWhenReady == true) advance()
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).roundToInt()

    private fun immersive() {
        if (!isInPictureInPictureMode) {
            window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_FULLSCREEN or
                View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
        }
    }

    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        if (focused) immersive()
    }

    private fun resize() {
        if (view.width <= 0 || view.height <= 0) return
        val screen = view.width.toFloat() / view.height
        val fill = !isInPictureInPictureMode && aspect > 0f &&
            (fit == 2 || fit == 0 && min(screen / aspect, aspect / screen) >= .92f)
        view.resizeMode = if (fill) AspectRatioFrameLayout.RESIZE_MODE_ZOOM
            else AspectRatioFrameLayout.RESIZE_MODE_FIT
    }

    override fun onVideoSizeChanged(size: VideoSize) {
        aspect = if (size.height > 0) size.width * size.pixelWidthHeightRatio / size.height else 0f
        resize()
        updateStatus()
    }

    private fun updateStatus() {
        val engine = player ?: return
        val state = when {
            !engine.playWhenReady -> "Paused"
            engine.playbackState == Player.STATE_READY -> "LIVE"
            else -> "Connecting…"
        }
        val height = engine.videoSize.height
        val quality = if (height > 0) "  ·  ${height}p" else ""
        val lowLabel = if (low || streams.getJSONObject(index).optBoolean("prefer_low")) "  ·  Low" else ""
        status.text = "$state  ·  ${index+1}/${streams.length()}$quality$lowLabel"
    }

    private data class Audio(val group: Tracks.Group, val index: Int) {
        val format = group.getTrackFormat(index)
        val code = format.language.orEmpty()
        val selected = group.isTrackSelected(index)
        val title = when (code) {
            "te", "tel" -> "Telugu · తెలుగు"
            "mul" -> format.label ?: "Original"
            "zxx" -> format.label ?: "No commentary"
            "fl" -> "Floor"
            "reg" -> "Regional"
            "", "und" -> format.label.orEmpty()
            else -> Locale.forLanguageTag(code).getDisplayLanguage(Locale.ENGLISH)
        }
        fun matches(language: String): Boolean =
            if (code.isBlank() || code == "und") format.label?.equals(language, true) == true
            else code.substringBefore('-').equals(language.substringBefore('-'), true)
    }

    private fun audioTracks(tracks: Tracks) = tracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }
        .flatMap { group -> (0 until group.length).filter { group.isTrackSupported(it) }.map { Audio(group, it) } }

    private fun chooseTrack(engine: ExoPlayer, audio: Audio) {
        engine.trackSelectionParameters = engine.trackSelectionParameters.buildUpon()
            .setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, false)
            .setOverrideForType(TrackSelectionOverride(audio.group.mediaTrackGroup, audio.index))
            .build()
    }

    private fun showAudio() {
        val engine = player ?: return
        val choices = audioTracks(engine.currentTracks)
        if (choices.size < 2) return
        val names = choices.mapIndexed { i, track ->
            if (track.title.isBlank()) "Track ${i+1}"
            else if (choices.count { it.title == track.title } > 1) "${track.title} · ${i+1}"
            else track.title
        }
        audioDialog = AlertDialog.Builder(this).setTitle("Audio language")
            .setSingleChoiceItems(names.toTypedArray(), choices.indexOfFirst { it.selected }) { dialog, i ->
                val track = choices[i]
                if (track.code.isNotBlank() && track.code != "und") {
                    languages = arrayOf(track.code, track.title)
                    selectedLanguage = true
                } else {
                    languages = arrayOf(track.title)
                    selectedLanguage = track.title.isNotBlank()
                }
                chooseTrack(engine, track)
                dialog.dismiss()
            }
            .setOnDismissListener { audioDialog = null; immersive() }.show()
    }

    private var firstSelection = true
    private var inspectRenditions = false
    override fun onTracksChanged(tracks: Tracks) {
        val engine = player ?: return
        val choices = audioTracks(tracks)
        audioButton.visibility = if (choices.size > 1) View.VISIBLE else View.GONE
        audioButton.contentDescription = "Audio language: ${choices.find { it.selected }?.title.orEmpty()}"
        if (!firstSelection || tracks.groups.isEmpty()) return
        firstSelection = false
        val preferred = choices.firstOrNull { track -> languages.any(track::matches) }
        if (preferred != null && !preferred.selected) chooseTrack(engine, preferred)
        else if (preferred == null && (selectedLanguage ||
                requireDub && (streams.getJSONObject(index).optJSONArray("audio")?.length() ?: 0) > 1)) {
            handler.removeCallbacks(failed)
            handler.post(failed)
        }
    }

    private fun key(stream: JSONObject) = "$network:${stream.getString("url").hashCode()}"

    private val monitor = object : Runnable {
        override fun run() {
            val engine = player ?: return
            val now = SystemClock.elapsedRealtime()
            val position = engine.currentPosition
            if (!engine.playWhenReady || engine.playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE) {
                lastProgress = now
            } else if (videoReady && engine.isPlaying && position != lastPosition) {
                lastProgress = now
                if (!playing) {
                    playing = true
                    val k = key(streams.getJSONObject(index))
                    history.edit().putLong(k, System.currentTimeMillis()).putLong("$k:ms", now-startedAt).apply()
                }
            } else if (now - lastProgress > when {
                    !playing && inspectRenditions -> 16000L
                    streams.length() == 1 -> 10000L
                    playing -> 3000L
                    else -> 6000L
                }) {
                advance()
                return
            }
            lastPosition = position
            handler.postDelayed(this, 400)
        }
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val channel = JSONObject(intent.getStringExtra("channel")!!)
        stationName = channel.getString("name")
        streams = channel.getJSONArray("streams")
        low = channel.getBoolean("low")
        val codes = channel.getJSONArray("codes")
        languages = Array(codes.length()) { codes.getString(it) }
        requireDub = channel.optBoolean("requireDub")
        fit = fitNames.indexOf(channel.optString("picture"))
        if (fit < 0) fit = history.getInt("picture", 0).coerceIn(fitNames.indices)
        val cm = getSystemService(CONNECTIVITY_SERVICE) as ConnectivityManager
        val caps = cm.getNetworkCapabilities(cm.activeNetwork)
        network = when {
            caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true -> "wifi"
            caps?.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) == true -> "mobile"
            else -> "other"
        }
        val now = System.currentTimeMillis()
        val cleanup = history.edit()
        history.all.forEach { (k, value) ->
            if (!k.endsWith(":ms") && value is Long && now - kotlin.math.abs(value) > 604800000L)
                cleanup.remove(k).remove("$k:ms")
        }
        cleanup.apply()
        if (!channel.optBoolean("preserveOrder")) {
            val ranked = (0 until streams.length()).map { streams.getJSONObject(it) }.sortedBy {
                val k = key(it)
                val seen = history.getLong(k, 0L)
                when {
                    seen > now-604800000L -> history.getLong("$k:ms", 0L).coerceAtMost(9000L)
                    seen < 0 && now+seen < 600000L -> 20000L
                    else -> 10000L
                }
            }
            streams = JSONArray(ranked)
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        immersive()
        view = PlayerView(this).apply {
            controllerShowTimeoutMs = 3200
            controllerHideOnTouch = true
            setShowSubtitleButton(true)
            setShowBuffering(PlayerView.SHOW_BUFFERING_ALWAYS)
            setShowNextButton(false)
            setShowPreviousButton(false)
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> resize() }
        }
        bar = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                intArrayOf(0xe8000000.toInt(), 0x94000000.toInt(), Color.TRANSPARENT))
            setPadding(dp(16), dp(10), dp(12), dp(24))
            setOnApplyWindowInsetsListener { _, insets ->
                if (Build.VERSION.SDK_INT >= 28) {
                    val cutout = insets.displayCutout
                    setPadding(dp(16) + (cutout?.safeInsetLeft ?: 0), dp(10) + (cutout?.safeInsetTop ?: 0),
                        dp(12) + (cutout?.safeInsetRight ?: 0), dp(24))
                }
                insets
            }
        }
        label = TextView(this).apply {
            setTextColor(Color.WHITE); textSize = 17f; maxLines = 1
            ellipsize = TextUtils.TruncateAt.END; text = stationName
        }
        status = TextView(this).apply {
            setTextColor(0xffc0fa55.toInt()); textSize = 12f; maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        bar.addView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(label); addView(status)
        }, LinearLayout.LayoutParams(0, -2, 1f))
        fun pill(color: Int) = GradientDrawable().apply { setColor(color); cornerRadius = dp(24).toFloat() }
        fun action(text: String, run: () -> Unit): Button {
            val button = Button(this).apply {
                this.text = text; isAllCaps = false; textSize = 13f
                minWidth = dp(48); minimumWidth = dp(48)
                setTextColor(Color.WHITE); setPadding(dp(10), 0, dp(10), 0)
                background = StateListDrawable().apply {
                    addState(intArrayOf(android.R.attr.state_pressed), pill(0xff365d19.toInt()))
                    addState(intArrayOf(android.R.attr.state_focused), pill(0xff456820.toInt()))
                    addState(intArrayOf(), pill(0xb52a3038.toInt()))
                }
                setOnClickListener { run(); view.showController() }
            }
            bar.addView(button, LinearLayout.LayoutParams(-2, dp(48)).apply { marginStart = dp(5) })
            return button
        }
        audioButton = action("Audio") { showAudio() }.apply { visibility = View.GONE }
        fitButton = action(fitNames[fit]) {
            fit = (fit + 1) % fitNames.size
            history.edit().putInt("picture", fit).apply()
            fitButton.text = fitNames[fit]
            resize()
            Toast.makeText(this, listOf("Smart fit", "Fit · Entire picture", "Fill · Crop to screen")[fit],
                Toast.LENGTH_SHORT).show()
        }
        if (streams.length() > 1) action("Next") { index = (index + 1) % streams.length(); load() }
        if (supportsPip()) action("PiP") { pip() }
        action("Close") { finish() }
        setContentView(FrameLayout(this).apply {
            addView(view, FrameLayout.LayoutParams(-1, -1))
            addView(bar, FrameLayout.LayoutParams(-1, -2, Gravity.TOP))
        })
        view.setControllerVisibilityListener(PlayerView.ControllerVisibilityListener { visibility ->
            bar.visibility = if (isInPictureInPictureMode) View.GONE else visibility
        })
        view.requestFocus()
    }

    override fun onStart() {
        super.onStart()
        val buffers = DefaultLoadControl.Builder()
            .setBufferDurationsMs(5000, 24000, 750, 1500).build()
        player = ExoPlayer.Builder(this, Mp2Renderers(this)).setLoadControl(buffers).build().also {
            view.player = it
            it.addListener(this)
        }
        load()
    }

    private fun load() {
        val engine = player ?: return
        handler.removeCallbacks(failed)
        handler.removeCallbacks(monitor)
        startedAt = SystemClock.elapsedRealtime()
        lastProgress = startedAt
        lastPosition = -1L
        playing = false
        audioDialog?.dismiss()
        audioButton.visibility = View.GONE
        val stream = streams.getJSONObject(index)
        // A running audio clock alone isn't a successful tune for a TV stream.
        videoReady = stream.optInt("height") == 0
        val headers = mutableMapOf<String, String>()
        stream.optJSONObject("headers")?.let { obj ->
            obj.keys().forEach { key -> headers[key] = obj.getString(key) }
        }
        val http = DefaultHttpDataSource.Factory()
            .setConnectTimeoutMs(5500).setReadTimeoutMs(7500)
            .setUserAgent(headers.remove("User-Agent") ?: "Mozilla/5.0")
            .setDefaultRequestProperties(headers)
        engine.trackSelectionParameters = engine.trackSelectionParameters.buildUpon()
            .clearOverridesOfType(C.TRACK_TYPE_AUDIO)
            .setPreferredAudioLanguages(*languages.filter { it.matches(Regex("[a-z]{2,3}(-[A-Z]{2})?")) }.toTypedArray())
            .setPreferredAudioLabels(*languages)
            .setForceLowestBitrate(low || stream.optBoolean("prefer_low")).build()
        val item = MediaItem.Builder().setUri(stream.getString("url"))
            .setMimeType(MimeTypes.APPLICATION_M3U8).build()
        // A master can advertise only the default audio codec (e.g. AC-3)
        // while the other languages actually use MP2. Inspect the media for
        // those tracks before Media3 decides which languages are supported.
        val audio = stream.optJSONArray("audio")
        inspectRenditions = audio != null && audio.length() > 1 &&
            (0 until audio.length()).any { audio.optString(it) == "Telugu" }
        engine.setMediaSource(HlsMediaSource.Factory(http)
            .setAllowChunklessPreparation(!inspectRenditions).createMediaSource(item))
        firstSelection = true
        updateStatus()
        engine.prepare()
        engine.play()
        handler.postDelayed(monitor, 400)
    }

    private fun advance() {
        if (player == null || isFinishing) return
        history.edit().putLong(key(streams.getJSONObject(index)), -System.currentTimeMillis()).apply()
        if (++index >= streams.length()) {
            index = 0
            if (low) {
                Toast.makeText(this, "No working stream for $stationName", Toast.LENGTH_LONG).show()
                finish()
                return
            }
            low = true
        }
        load()
    }

    override fun onPlayerError(error: PlaybackException) {
        handler.removeCallbacks(failed)
        handler.post(failed)
    }

    override fun onRenderedFirstFrame() {
        videoReady = true
    }

    override fun onPlaybackStateChanged(state: Int) {
        updateStatus()
        if (state == Player.STATE_ENDED) {
            handler.removeCallbacks(failed)
            handler.post(failed)
        }
    }

    override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) = updateStatus()

    private fun supportsPip() = Build.VERSION.SDK_INT >= 26 &&
        packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

    private fun pip() {
        if (Build.VERSION.SDK_INT >= 26 && supportsPip() && !isFinishing) {
            val params = PictureInPictureParams.Builder()
            if (aspect > 0) params.setAspectRatio(Rational((aspect.coerceIn(.42f, 2.38f) * 1000).roundToInt(), 1000))
            try { enterPictureInPictureMode(params.build()) } catch (_: IllegalStateException) {
                // The system may disable PiP while the device is locked.
            }
        }
    }

    override fun onPictureInPictureModeChanged(active: Boolean) {
        super.onPictureInPictureModeChanged(active)
        view.useController = !active
        bar.visibility = if (active) View.GONE else View.VISIBLE
        if (active) audioDialog?.dismiss() else { immersive(); view.showController() }
        resize()
    }

    override fun onUserLeaveHint() {
        if (player?.isPlaying == true) pip()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN && event.keyCode == KeyEvent.KEYCODE_MEDIA_NEXT) {
            index = (index + 1) % streams.length()
            load()
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun onStop() {
        audioDialog?.dismiss()
        handler.removeCallbacksAndMessages(null)
        view.player = null
        player?.removeListener(this)
        player?.release()
        player = null
        super.onStop()
    }
}

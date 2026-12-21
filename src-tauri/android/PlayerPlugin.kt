package io.github.tarke4618.iptv

import android.app.Activity
import android.app.PictureInPictureParams
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.speech.RecognizerIntent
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
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.ui.PlayerView
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import org.json.JSONObject

@TauriPlugin
class PlayerPlugin(private val host: Activity) : Plugin(host) {
    @Command
    fun openGuide(invoke: Invoke) {
        val url = JSONObject(invoke.getRawArgs()).getString("url")
        host.runOnUiThread {
            try {
                host.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)))
                invoke.resolve()
            } catch (e: Exception) {
                invoke.reject("Could not open provider", e)
            }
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
    private lateinit var stationName: String
    private var player: ExoPlayer? = null
    private var index = 0
    private var low = false
    private var telugu = false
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
        telugu = channel.optBoolean("telugu")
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
        if (!channel.optBoolean("manual")) {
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
        window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_FULLSCREEN or
            View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
        view = PlayerView(this).apply {
            setShowSubtitleButton(true)
            setShowBuffering(PlayerView.SHOW_BUFFERING_ALWAYS)
            setShowNextButton(false)
            setShowPreviousButton(false)
        }
        bar = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(0x99000000.toInt())
            setPadding(16, 12, 16, 12)
        }
        label = TextView(this).apply { setTextColor(Color.WHITE); maxLines = 2 }
        bar.addView(label, LinearLayout.LayoutParams(0, -2, 1f))
        fun action(text: String, run: () -> Unit) {
            bar.addView(Button(this).apply { this.text = text; setOnClickListener { run() } })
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
        player = ExoPlayer.Builder(this).setLoadControl(buffers).build().also {
            if (telugu) {
                it.trackSelectionParameters = it.trackSelectionParameters.buildUpon()
                    .setPreferredAudioLanguages("te", "tel", "te-IN")
                    .setPreferredAudioLabels("Telugu", "తెలుగు", "tel", "te")
                    .build()
            }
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
            .setForceLowestBitrate(low || stream.optBoolean("prefer_low")).build()
        val item = MediaItem.Builder().setUri(stream.getString("url"))
            .setMimeType(MimeTypes.APPLICATION_M3U8).build()
        val quality = if (low || stream.optBoolean("prefer_low")) " · Low" else ""
        label.text = "$stationName · ${index+1}/${streams.length()}$quality"
        engine.setMediaSource(HlsMediaSource.Factory(http).createMediaSource(item))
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
        if (state == Player.STATE_ENDED) {
            handler.removeCallbacks(failed)
            handler.post(failed)
        }
    }

    private fun supportsPip() = Build.VERSION.SDK_INT >= 26 &&
        packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

    private fun pip() {
        if (Build.VERSION.SDK_INT >= 26 && supportsPip() && !isFinishing) {
            enterPictureInPictureMode(PictureInPictureParams.Builder().build())
        }
    }

    override fun onPictureInPictureModeChanged(active: Boolean) {
        super.onPictureInPictureModeChanged(active)
        view.useController = !active
        bar.visibility = if (active) View.GONE else View.VISIBLE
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
        handler.removeCallbacksAndMessages(null)
        view.player = null
        player?.removeListener(this)
        player?.release()
        player = null
        super.onStop()
    }
}

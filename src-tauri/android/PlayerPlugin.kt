package io.github.tarke4618.iptv

import android.app.Activity
import android.app.PictureInPictureParams
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.ui.PlayerView
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import org.json.JSONArray
import org.json.JSONObject

@TauriPlugin
class PlayerPlugin(private val host: Activity) : Plugin(host) {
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
    private val handler = Handler(Looper.getMainLooper())
    private val stalled = Runnable { advance() }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val channel = JSONObject(intent.getStringExtra("channel")!!)
        stationName = channel.getString("name")
        streams = channel.getJSONArray("streams")
        low = channel.getBoolean("low")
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
        player = ExoPlayer.Builder(this).build().also {
            view.player = it
            it.addListener(this)
        }
        load()
    }

    private fun load() {
        val engine = player ?: return
        handler.removeCallbacks(stalled)
        val stream = streams.getJSONObject(index)
        val headers = mutableMapOf<String, String>()
        stream.optJSONObject("headers")?.let { obj ->
            obj.keys().forEach { key -> headers[key] = obj.getString(key) }
        }
        val http = DefaultHttpDataSource.Factory()
            .setConnectTimeoutMs(5500).setReadTimeoutMs(7500)
            .setUserAgent(headers.remove("User-Agent") ?: "Mozilla/5.0")
            .setDefaultRequestProperties(headers)
        engine.trackSelectionParameters = engine.trackSelectionParameters.buildUpon()
            .setForceLowestBitrate(low).build()
        val item = MediaItem.Builder().setUri(stream.getString("url"))
            .setMimeType(MimeTypes.APPLICATION_M3U8).build()
        label.text = "$stationName · ${index+1}/${streams.length()}"
        engine.setMediaSource(HlsMediaSource.Factory(http).createMediaSource(item))
        engine.prepare()
        engine.play()
        handler.postDelayed(stalled, 12000)
    }

    private fun advance() {
        if (player == null || isFinishing) return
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
        handler.removeCallbacks(stalled)
        handler.post(stalled)
    }

    override fun onPlaybackStateChanged(state: Int) {
        when (state) {
            Player.STATE_READY -> handler.removeCallbacks(stalled)
            Player.STATE_BUFFERING -> {
                handler.removeCallbacks(stalled)
                handler.postDelayed(stalled, 12000)
            }
            Player.STATE_ENDED -> handler.post(stalled)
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
            advance()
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

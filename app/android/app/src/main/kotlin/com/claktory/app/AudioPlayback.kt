package com.claktory.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/** A [Ticker] on the main thread's looper. */
class MainTicker(private val main: Handler = Handler(Looper.getMainLooper())) : Ticker {
    private var running: Runnable? = null

    override fun start(every: Long, tick: () -> Unit) {
        stop()
        val next = object : Runnable {
            override fun run() {
                tick()
                main.postDelayed(this, every)
            }
        }
        running = next
        main.postDelayed(next, every)
    }

    override fun stop() {
        running?.let(main::removeCallbacks)
        running = null
    }
}

/** One recording or sound file, ready to play, as [AudioCore] uses it: [MediaSound] on a phone, a fake in tests. */
interface Sound {
    val durationMs: Int
    val positionMs: Int
    val playing: Boolean

    /** Plays at [rate] (1 is as recorded). Throws if it can't. */
    fun play(rate: Float)

    /** Changes how fast it plays while it plays. */
    fun setRate(rate: Float)

    fun pause()

    fun seekTo(ms: Int)

    fun release()
}

/** What plays: a voice message, or a sound file a viewer shows (named in the media controls). */
enum class AudioKind(val unplayable: String) {
    VOICE("This recording can't be played."),
    FILE("This file can't be played."),
    ;

    companion object {
        /** factory/audio's kind: "file", or a voice message as before kinds were sent. */
        fun of(name: Any?): AudioKind = if (name == "file") FILE else VOICE
    }
}

/** A sound file's line in the media controls and on the lock screen, as it is now. */
data class NowPlaying(
    val title: String,
    val subtitle: String,
    val durationMs: Int,
    val positionMs: Int,
    val playing: Boolean,
    val rate: Float,
)

/**
 * factory/audio's player, as on the iPhone (app/macos/Runner/
 * AudioPlayer.swift, which the iPhone builds): one recording at a time,
 * from a file on this device. play(path, fromMs, kind) starts that file,
 * or resumes it from fromMs; whatever played before stops, saying so
 * first. pause, seek, rate (0.5 to 2, back to 1 for each new file), stop,
 * and prepare (a file's length, without playing it or stopping what
 * plays). While one plays, about every 100 ms, and on every change, [emit]
 * gets {path, positionMs, durationMs, rate, state: playing | paused |
 * ended | stopped}. [active] says what starts needing the speaker (the
 * audio focus), and null when nothing does. A sound file is also shown in
 * the media controls ([nowPlaying], null when there's none), whose play,
 * pause, ±15 s and seek come back through [resume], [pause], [skip] and
 * [seek]. Pure logic over [open], [probe] and a [Ticker], tested on the
 * JVM.
 */
class AudioCore(
    /** Opens the file, calling back when it plays to its end; throws if it can't be played. */
    private val open: (path: String, kind: AudioKind, onEnd: () -> Unit) -> Sound,
    private val ticker: Ticker,
    private val emit: (Map<String, Any>) -> Unit,
    private val active: (AudioKind?) -> Unit = {},
    private val nowPlaying: (NowPlaying?) -> Unit = {},
    /** The file's length in ms, without playing it; throws if it can't be played. */
    private val probe: (path: String) -> Int = { path ->
        val sound = open(path, AudioKind.FILE) {}
        try {
            sound.durationMs
        } finally {
            sound.release()
        }
    },
) : SoundControls {
    class Refused(kind: AudioKind) : Exception(kind.unplayable)

    private var sound: Sound? = null
    private var path: String? = null
    private var kind = AudioKind.VOICE
    private var title = ""
    private var subtitle = ""
    private var rate = 1f
    private var ticking = false

    /** Paused by a call, to play on when it ends: a sound file only. */
    private var interrupted = false

    fun play(path: String, fromMs: Int, kind: AudioKind = AudioKind.VOICE, title: String = "", subtitle: String = "") {
        if (path != this.path || sound == null) {
            stop()
            lateinit var opened: Sound
            opened = try {
                open(path, kind) { ended(opened) }
            } catch (error: Exception) {
                throw Refused(kind)
            }
            sound = opened
            this.path = path
            rate = 1f
        }
        this.kind = kind
        this.title = title
        this.subtitle = subtitle
        interrupted = false
        val sound = sound!!
        active(kind)
        sound.seekTo(fromMs.coerceIn(0, sound.durationMs.coerceAtLeast(0)))
        try {
            sound.play(rate)
        } catch (error: Exception) {
            throw Refused(kind)
        }
        ticking = true
        ticker.start(TICK_MS) { report("playing") }
        changed("playing")
    }

    /** How long the file at [path] plays, in ms, leaving what plays as it is. */
    fun prepare(path: String): Int {
        val sound = sound
        if (path == this.path && sound != null) return sound.durationMs
        return try {
            probe(path)
        } catch (error: Exception) {
            throw Refused(AudioKind.FILE)
        }
    }

    override fun pause() {
        val sound = sound ?: return
        runCatching { sound.pause() }
        interrupted = false
        stopTicking()
        changed("paused")
    }

    /** Plays on from where it is: from the media controls, or after a call. Whether it plays. */
    override fun resume(): Boolean {
        val sound = sound ?: return false
        val path = path ?: return false
        return runCatching { play(path, sound.positionMs, kind, title, subtitle) }.isSuccess
    }

    override fun seek(ms: Int) {
        val sound = sound ?: return
        sound.seekTo(ms.coerceIn(0, sound.durationMs.coerceAtLeast(0)))
        changed(if (sound.playing) "playing" else "paused")
    }

    /** Moves by [deltaMs] from where it is: the media controls' ±15 s. */
    override fun skip(deltaMs: Int) {
        val sound = sound ?: return
        seek(sound.positionMs + deltaMs)
    }

    fun rate(rate: Float) {
        this.rate = rate.coerceIn(MIN_RATE, MAX_RATE)
        val sound = sound ?: return
        if (sound.playing) runCatching { sound.setRate(this.rate) }
        changed(if (sound.playing) "playing" else "paused")
    }

    /** Done with what played, telling the app. */
    override fun stop() {
        val sound = sound ?: return
        runCatching { sound.pause() }
        stopTicking()
        report("stopped")
        release(sound)
    }

    /**
     * The headphones went, or something else took the speaker for good:
     * paused, as the iPhone does, for the app to play on from there.
     */
    fun interrupt() {
        pauseIfPlaying()
        interrupted = false
    }

    /**
     * Something took the speaker for a while (a call). A sound file plays
     * on by itself once it's given back ([focusBack]), as music does; a
     * voice message stays paused.
     */
    fun focusLost() {
        if (pauseIfPlaying() && kind == AudioKind.FILE) interrupted = true
    }

    fun focusBack() {
        if (interrupted) resume()
        interrupted = false
    }

    /** The app left the screen: a voice message pauses, as on the iPhone; a sound file plays on. */
    fun leftScreen() {
        if (kind == AudioKind.VOICE) interrupt()
    }

    private fun pauseIfPlaying(): Boolean {
        val sound = sound ?: return false
        if (!sound.playing && !ticking) return false
        runCatching { sound.pause() }
        stopTicking()
        changed("paused")
        return true
    }

    private fun ended(sound: Sound) {
        if (sound !== this.sound) return
        val path = path ?: return
        stopTicking()
        emit(event(path, sound.durationMs, sound.durationMs, "ended"))
        release(sound)
    }

    private fun release(sound: Sound) {
        runCatching { sound.release() }
        this.sound = null
        path = null
        interrupted = false
        active(null)
        nowPlaying(null)
    }

    private fun stopTicking() {
        ticker.stop()
        ticking = false
    }

    /** A change the media controls show too, unlike a tick. */
    private fun changed(state: String) {
        report(state)
        val sound = sound ?: return
        nowPlaying(
            if (kind == AudioKind.FILE) {
                NowPlaying(title, subtitle, sound.durationMs, sound.positionMs, state == "playing", rate)
            } else {
                null
            },
        )
    }

    private fun report(state: String) {
        val sound = sound ?: return
        val path = path ?: return
        emit(event(path, sound.positionMs, sound.durationMs, state))
    }

    private fun event(path: String, positionMs: Int, durationMs: Int, state: String): Map<String, Any> =
        mapOf("path" to path, "positionMs" to positionMs, "durationMs" to durationMs, "rate" to rate.toDouble(), "state" to state)

    companion object {
        const val TICK_MS = 100L
        const val SKIP_MS = 15_000
        const val MIN_RATE = 0.5f
        const val MAX_RATE = 2f
    }
}

/** A file played by the system's [MediaPlayer]: a voice message as speech, a sound file as music. */
class MediaSound(path: String, kind: AudioKind, onEnd: () -> Unit) : Sound {
    private val player = MediaPlayer()

    /** The speed last given to the player; setting one starts it playing, so only while it plays. */
    private var applied = 1f

    init {
        try {
            player.setAudioAttributes(attributes(kind))
            player.setDataSource(path)
            player.prepare()
        } catch (error: Exception) {
            player.release()
            throw error
        }
        player.setOnCompletionListener { onEnd() }
    }

    override val durationMs get() = runCatching { player.duration }.getOrDefault(0).coerceAtLeast(0)
    override val positionMs get() = runCatching { player.currentPosition }.getOrDefault(0).coerceAtLeast(0)
    override val playing get() = runCatching { player.isPlaying }.getOrDefault(false)

    override fun play(rate: Float) {
        player.start()
        if (rate != applied) setRate(rate)
    }

    override fun setRate(rate: Float) {
        player.playbackParams = player.playbackParams.setSpeed(rate)
        applied = rate
    }

    override fun pause() {
        if (player.isPlaying) player.pause()
    }

    override fun seekTo(ms: Int) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            player.seekTo(ms.toLong(), MediaPlayer.SEEK_CLOSEST)
        } else {
            player.seekTo(ms)
        }
    }

    override fun release() = player.release()

    companion object {
        fun attributes(kind: AudioKind): AudioAttributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(if (kind == AudioKind.FILE) AudioAttributes.CONTENT_TYPE_MUSIC else AudioAttributes.CONTENT_TYPE_SPEECH)
            .build()
    }
}

/**
 * factory/audio and factory/audio/events on Android: [AudioCore] with the
 * system's player. While something plays it holds the audio focus, as the
 * iPhone's playback session does: other apps' sound pauses and resumes
 * after. Headphones unplugged, or another app taking the speaker, pauses
 * it; a call pauses it too, and a sound file plays on after. A voice
 * message pauses when the app leaves the screen; a sound file plays on,
 * with the screen locked too, shown in the media controls ([SoundSession]).
 */
class AudioChannel(
    messenger: BinaryMessenger,
    private val context: Context,
) : MethodChannel.MethodCallHandler, EventChannel.StreamHandler, HostLifecycle, AutoCloseable {
    private val channel = MethodChannel(messenger, "factory/audio")
    private val events = EventChannel(messenger, "factory/audio/events")
    private val main = Handler(Looper.getMainLooper())
    private var sink: EventChannel.EventSink? = null
    private val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private var focus: AudioFocusRequest? = null
    private var focusKind: AudioKind? = null
    private val focusChanged = AudioManager.OnAudioFocusChangeListener { change ->
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> core.interrupt()
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> core.focusLost()
            // A sound file plays on under a notification's sound, quieter (Android 8+ lowers it by itself).
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> if (focusKind != AudioKind.FILE) core.focusLost()
            AudioManager.AUDIOFOCUS_GAIN -> core.focusBack()
        }
    }
    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) core.interrupt()
        }
    }
    private var listening = false
    private val session = SoundSession(context)

    val core: AudioCore = AudioCore(
        open = { path, kind, onEnd -> MediaSound(path, kind) { main.post(onEnd) } },
        ticker = MainTicker(main),
        emit = { event -> sink?.success(event) },
        active = { kind -> if (kind != null) hold(kind) else letGo() },
        nowPlaying = { now -> session.show(now) },
    )

    init {
        channel.setMethodCallHandler(this)
        events.setStreamHandler(this)
        session.controls = core
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "play" -> {
                val arguments = call.arguments as? Map<*, *>
                val kind = AudioKind.of(arguments?.get("kind"))
                val path = arguments?.get("path") as? String ?: return result.error("failed", kind.unplayable, null)
                val from = (arguments["fromMs"] as? Number)?.toInt() ?: 0
                try {
                    core.play(path, from, kind, arguments["title"] as? String ?: "", arguments["subtitle"] as? String ?: "")
                    result.success(null)
                } catch (refused: AudioCore.Refused) {
                    result.error("failed", refused.message, null)
                }
            }
            "prepare" -> {
                val path = (call.arguments as? Map<*, *>)?.get("path") as? String
                    ?: return result.error("failed", AudioKind.FILE.unplayable, null)
                try {
                    result.success(mapOf("durationMs" to core.prepare(path)))
                } catch (refused: AudioCore.Refused) {
                    result.error("failed", refused.message, null)
                }
            }
            "pause" -> {
                core.pause()
                result.success(null)
            }
            "seek" -> {
                (call.arguments as? Number)?.let { core.seek(it.toInt()) }
                result.success(null)
            }
            "rate" -> {
                (call.arguments as? Number)?.let { core.rate(it.toFloat()) }
                result.success(null)
            }
            "stop" -> {
                core.stop()
                result.success(null)
            }
            else -> result.notImplemented()
        }
    }

    override fun onPause() = core.leftScreen()

    private fun hold(kind: AudioKind) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (focus == null || focusKind != kind) {
                focus?.let(audio::abandonAudioFocusRequest)
                val request = AudioFocusRequest.Builder(
                    if (kind == AudioKind.FILE) AudioManager.AUDIOFOCUS_GAIN else AudioManager.AUDIOFOCUS_GAIN_TRANSIENT,
                )
                    .setAudioAttributes(MediaSound.attributes(kind))
                    // Speech isn't ducked under something else: it pauses.
                    .setWillPauseWhenDucked(kind == AudioKind.VOICE)
                    .setOnAudioFocusChangeListener(focusChanged, main)
                    .build()
                focus = request
                focusKind = kind
                audio.requestAudioFocus(request)
            }
        } else if (focusKind != kind) {
            @Suppress("DEPRECATION")
            audio.requestAudioFocus(
                focusChanged,
                AudioManager.STREAM_MUSIC,
                if (kind == AudioKind.FILE) AudioManager.AUDIOFOCUS_GAIN else AudioManager.AUDIOFOCUS_GAIN_TRANSIENT,
            )
            focusKind = kind
        }
        if (!listening) {
            // Only the system sends it; before Android 13 androidx's
            // permission keeps every other app out too, as ShareSheet's.
            ContextCompat.registerReceiver(
                context,
                noisy,
                IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
                ContextCompat.RECEIVER_NOT_EXPORTED,
            )
            listening = true
        }
    }

    private fun letGo() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            focus?.let(audio::abandonAudioFocusRequest)
            focus = null
        } else if (focusKind != null) {
            @Suppress("DEPRECATION")
            audio.abandonAudioFocus(focusChanged)
        }
        focusKind = null
        if (listening) {
            runCatching { context.unregisterReceiver(noisy) }
            listening = false
        }
    }

    override fun onListen(arguments: Any?, events: EventChannel.EventSink?) {
        sink = events
    }

    override fun onCancel(arguments: Any?) {
        sink = null
    }

    override fun close() {
        core.stop()
        letGo()
        session.close()
        channel.setMethodCallHandler(null)
        events.setStreamHandler(null)
    }
}

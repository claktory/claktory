package com.claktory.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock

/** What the media controls ask of what plays. */
interface SoundControls {
    fun resume(): Boolean

    fun pause()

    fun seek(ms: Int)

    fun skip(deltaMs: Int)

    /** Done with it: the notification was swiped away. */
    fun stop()
}

/**
 * A sound file in the system's media controls, as the iPhone's Now Playing
 * shows it: its title and subtitle on the lock screen, in the notification
 * shade and on headphones, with play, pause, back and forward 15 seconds
 * and the scrubber, each told to [controls]. A media session and its
 * notification, and [PlaybackService] in the foreground while it plays,
 * so it plays on with the screen locked or in another app. A voice message
 * shows none of it.
 */
class SoundSession(private val context: Context) : AutoCloseable {
    var controls: SoundControls? = null
        set(value) {
            field = value
            PlaybackService.controls = value
        }

    private val main = Handler(Looper.getMainLooper())
    private var session: MediaSession? = null

    private val callback = object : MediaSession.Callback() {
        override fun onPlay() {
            controls?.resume()
        }

        override fun onPause() {
            controls?.pause()
        }

        override fun onSeekTo(pos: Long) {
            controls?.seek(pos.coerceIn(0, Int.MAX_VALUE.toLong()).toInt())
        }

        override fun onFastForward() {
            controls?.skip(AudioCore.SKIP_MS)
        }

        override fun onRewind() {
            controls?.skip(-AudioCore.SKIP_MS)
        }

        override fun onCustomAction(action: String, extras: android.os.Bundle?) {
            when (action) {
                ACTION_FORWARD -> controls?.skip(AudioCore.SKIP_MS)
                ACTION_BACK -> controls?.skip(-AudioCore.SKIP_MS)
            }
        }
    }

    /** Shows [now] in the media controls, or takes them away when it's null. */
    fun show(now: NowPlaying?) {
        if (now == null) {
            session?.let {
                it.isActive = false
                it.release()
            }
            session = null
            PlaybackService.end(context)
            return
        }
        val session = session ?: MediaSession(context, "Claktory").also {
            it.setCallback(callback, main)
            it.setSessionActivity(openApp(context))
            it.isActive = true
            session = it
        }
        session.setMetadata(
            MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, now.title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, now.subtitle)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, now.durationMs.toLong())
                .build(),
        )
        session.setPlaybackState(state(now))
        PlaybackService.show(context, notification(context, session, now), playing = now.playing)
    }

    override fun close() {
        show(null)
        if (PlaybackService.controls === controls) PlaybackService.controls = null
    }

    private fun state(now: NowPlaying): PlaybackState =
        PlaybackState.Builder()
            .setActions(
                PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or
                    PlaybackState.ACTION_SEEK_TO or PlaybackState.ACTION_FAST_FORWARD or PlaybackState.ACTION_REWIND,
            )
            .addCustomAction(
                PlaybackState.CustomAction.Builder(ACTION_BACK, context.getString(R.string.sound_back), R.drawable.ic_sound_back).build(),
            )
            .addCustomAction(
                PlaybackState.CustomAction.Builder(ACTION_FORWARD, context.getString(R.string.sound_forward), R.drawable.ic_sound_forward)
                    .build(),
            )
            .setState(
                if (now.playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                now.positionMs.toLong(),
                now.rate,
                SystemClock.elapsedRealtime(),
            )
            .build()

    companion object {
        const val ACTION_BACK = "com.claktory.app.sound.BACK"
        const val ACTION_FORWARD = "com.claktory.app.sound.FORWARD"
        const val ACTION_PLAY = "com.claktory.app.sound.PLAY"
        const val ACTION_PAUSE = "com.claktory.app.sound.PAUSE"
        const val ACTION_STOP = "com.claktory.app.sound.STOP"
        const val CHANNEL = "sound"
        const val NOTIFICATION_ID = 7_791

        /**
         * The media notification: the session's controls on the lock
         * screen and in the shade (Android 13+ draws them from the session
         * itself), and before Android 13 these three buttons.
         */
        fun notification(context: Context, session: MediaSession, now: NowPlaying): Notification {
            channel(context)
            val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(context, CHANNEL)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(context).setPriority(Notification.PRIORITY_LOW)
            }
            return builder
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(now.title)
                .setContentText(now.subtitle)
                .setContentIntent(openApp(context))
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setShowWhen(false)
                .setOngoing(now.playing)
                .setDeleteIntent(command(context, ACTION_STOP))
                .addAction(action(context, R.drawable.ic_sound_back, R.string.sound_back, ACTION_BACK))
                .addAction(
                    if (now.playing) {
                        action(context, R.drawable.ic_sound_pause, R.string.sound_pause, ACTION_PAUSE)
                    } else {
                        action(context, R.drawable.ic_sound_play, R.string.sound_play, ACTION_PLAY)
                    },
                )
                .addAction(action(context, R.drawable.ic_sound_forward, R.string.sound_forward, ACTION_FORWARD))
                .setStyle(Notification.MediaStyle().setMediaSession(session.sessionToken).setShowActionsInCompactView(0, 1, 2))
                .build()
        }

        private fun channel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java)
            if (manager.getNotificationChannel(CHANNEL) != null) return
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, context.getString(R.string.channel_sound), NotificationManager.IMPORTANCE_LOW).apply {
                    setShowBadge(false)
                },
            )
        }

        private fun action(context: Context, icon: Int, label: Int, command: String): Notification.Action =
            Notification.Action.Builder(
                android.graphics.drawable.Icon.createWithResource(context, icon),
                context.getString(label),
                command(context, command),
            ).build()

        /** A button's press, to [PlaybackService]: in the foreground, since it may start playing. */
        private fun command(context: Context, action: String): PendingIntent {
            val intent = Intent(context, PlaybackService::class.java).setAction(action)
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                PendingIntent.getForegroundService(context, action.hashCode(), intent, flags)
            } else {
                PendingIntent.getService(context, action.hashCode(), intent, flags)
            }
        }

        private fun openApp(context: Context): PendingIntent = PendingIntent.getActivity(
            context,
            NOTIFICATION_ID,
            Intent(context, MainActivity::class.java)
                .setAction(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }
}

/**
 * Keeps the app playing a sound file with the screen locked or in another
 * app: in the foreground with the media notification while it plays; when
 * it pauses, the notification stays (to play on from) and the foreground
 * goes. Its buttons' presses come here and go to the [SoundSession]'s
 * controls. Not exported: only this app's own notification reaches it.
 */
class PlaybackService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        running = this
    }

    override fun onDestroy() {
        if (running === this) running = null
        super.onDestroy()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val shown = latest
        if (shown == null) {
            // Started for a sound that has gone meanwhile: foreground for a
            // moment, as a foreground start must be, then nothing.
            foreground(placeholder())
            end()
            return START_NOT_STICKY
        }
        foreground(shown)
        val controls = controls
        when (intent?.action) {
            SoundSession.ACTION_PLAY -> controls?.resume()
            SoundSession.ACTION_PAUSE -> controls?.pause()
            SoundSession.ACTION_BACK -> controls?.skip(-AudioCore.SKIP_MS)
            SoundSession.ACTION_FORWARD -> controls?.skip(AudioCore.SKIP_MS)
            SoundSession.ACTION_STOP -> controls?.stop()
        }
        if (latest == null) end() else if (!playing) background()
        return START_NOT_STICKY
    }

    private fun foreground(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(SoundSession.NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        } else {
            startForeground(SoundSession.NOTIFICATION_ID, notification)
        }
    }

    /** Paused: out of the foreground, its notification left to play on from. */
    private fun background() {
        stopForeground(STOP_FOREGROUND_DETACH)
        latest?.let { notify(this, it) }
    }

    private fun end() {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun placeholder(): Notification {
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, SoundSession.CHANNEL)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder.setSmallIcon(R.drawable.ic_notification).build()
    }

    companion object {
        @Volatile
        private var running: PlaybackService? = null

        @Volatile
        private var latest: Notification? = null

        @Volatile
        private var playing = false

        /** Where the buttons' presses go: the app's one player, while it's there. */
        @Volatile
        var controls: SoundControls? = null

        /** Shows [notification]: in the foreground while [playing], left to play on from while paused. */
        fun show(context: Context, notification: Notification, playing: Boolean) {
            latest = notification
            this.playing = playing
            val service = running
            if (!playing) {
                if (service != null) service.background() else notify(context, notification)
                return
            }
            if (service != null) {
                service.foreground(notification)
                return
            }
            try {
                val intent = Intent(context, PlaybackService::class.java)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            } catch (refused: IllegalStateException) {
                // Not allowed to start from the background just now (Android
                // 12+'s ForegroundServiceStartNotAllowedException is one): it
                // plays on while the app stays open, and the notification
                // still shows.
                notify(context, notification)
            }
        }

        /** Nothing plays any more: no notification, no service. */
        fun end(context: Context) {
            latest = null
            playing = false
            running?.end()
            context.getSystemService(NotificationManager::class.java).cancel(SoundSession.NOTIFICATION_ID)
        }

        private fun notify(context: Context, notification: Notification) {
            try {
                context.getSystemService(NotificationManager::class.java).notify(SoundSession.NOTIFICATION_ID, notification)
            } catch (_: SecurityException) {
                // Notifications turned off (Android 13+): the session still shows in the media controls.
            }
        }
    }
}

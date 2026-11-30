package com.claktory.app

import android.annotation.TargetApi
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/** What the keep-alive does when the sends in flight change. */
enum class SendKeep { START, STOP, NOTHING }

/**
 * When the app stays in the foreground for its sends. From Android 14 a
 * cached app is frozen, and from Android 16 its network is cut seconds
 * after the person leaves, so a send they started would stall until they
 * come back. A short foreground service keeps the app running while sends
 * are in flight. Android starts one only for an app the person can see,
 * which is when they tap Send, and ends it after about 3 minutes; then
 * ([spent]) no other starts until the sends in flight have all finished,
 * and what's left finishes when the person comes back, as before 14.
 */
object SendKeepPolicy {
    const val FIRST_SDK = Build.VERSION_CODES.UPSIDE_DOWN_CAKE

    fun pending(count: Int, sdk: Int, running: Boolean, visible: Boolean, spent: Boolean): SendKeep = when {
        sdk < FIRST_SDK -> SendKeep.NOTHING
        count <= 0 -> if (running) SendKeep.STOP else SendKeep.NOTHING
        running || spent || !visible -> SendKeep.NOTHING
        else -> SendKeep.START
    }
}

/**
 * factory/sending, from the app's send queue:
 * - "pending" {count, to}: how many sends are in flight now, and the name
 *   of where they all go ("" when there are none or they go to several).
 *   Answers whether the app is kept in the foreground for them.
 * The service stops when the count is 0, when Android ends it, and when
 * the app's engine goes (nothing is left to finish the sends then).
 */
class SendingChannel(messenger: BinaryMessenger, private val context: Context) :
    MethodChannel.MethodCallHandler, AutoCloseable {
    private val channel = MethodChannel(messenger, "factory/sending")

    init {
        channel.setMethodCallHandler(this)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "pending" -> result.success(
                SendKeeper.pending(context, call.argument<Int>("count") ?: 0, call.argument<String>("to").orEmpty()),
            )
            else -> result.notImplemented()
        }
    }

    override fun close() {
        channel.setMethodCallHandler(null)
        SendKeeper.pending(context, 0, "")
    }
}

/** The keep-alive's state, for the app's one process: its channel and its service share it. */
object SendKeeper {
    @Volatile
    var running = false
        private set

    /** Android ended this run of sends' service; none starts again until they're done. */
    @Volatile
    var spent = false
        private set

    /** Where the sends in flight go, for the notification. */
    @Volatile
    var to = ""
        private set

    @Synchronized
    fun pending(context: Context, count: Int, to: String): Boolean {
        if (Build.VERSION.SDK_INT < SendKeepPolicy.FIRST_SDK) return false
        this.to = to
        if (count <= 0) spent = false
        when (SendKeepPolicy.pending(count, Build.VERSION.SDK_INT, running, Foreground.resumed, spent)) {
            SendKeep.START -> start(context)
            SendKeep.STOP -> {
                running = false
                context.stopService(Intent(context, SendService::class.java))
            }
            SendKeep.NOTHING -> if (running) SendService.update(context)
        }
        return running
    }

    @TargetApi(SendKeepPolicy.FIRST_SDK)
    private fun start(context: Context) {
        try {
            context.startForegroundService(Intent(context, SendService::class.java))
            running = true
        } catch (error: IllegalStateException) {
            // Android 12+ refuses a start from the background (ForegroundServiceStartNotAllowedException).
            Log.i("Claktory", "sends not kept in the foreground (${error.javaClass.simpleName})")
        }
    }

    @Synchronized
    internal fun ended(timedOut: Boolean) {
        running = false
        if (timedOut) spent = true
    }
}

/**
 * In the foreground while sends are in flight (shortService, Android 14+),
 * with a quiet notification Android shows only if it runs past a few
 * seconds.
 */
@TargetApi(SendKeepPolicy.FIRST_SDK)
class SendService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        current = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startForeground(NOTIFICATION_ID, notification(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_SHORT_SERVICE)
        if (!SendKeeper.running) stop(timedOut = false)
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int) = stop(timedOut = true)

    override fun onTimeout(startId: Int, fgsType: Int) = stop(timedOut = true)

    override fun onDestroy() {
        if (current === this) current = null
        SendKeeper.ended(timedOut = false)
        super.onDestroy()
    }

    private fun stop(timedOut: Boolean) {
        SendKeeper.ended(timedOut)
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    companion object {
        const val CHANNEL = "sending"
        const val NOTIFICATION_ID = 7_499

        /** The one running, for device tests (Android's own end comes after minutes). */
        @Volatile
        internal var current: SendService? = null

        /** The notification again, for a new place the sends go. */
        fun update(context: Context) {
            context.getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(context))
        }

        fun notification(context: Context): Notification {
            val manager = context.getSystemService(NotificationManager::class.java)
            if (manager.getNotificationChannel(CHANNEL) == null) {
                manager.createNotificationChannel(
                    NotificationChannel(CHANNEL, context.getString(R.string.channel_sending), NotificationManager.IMPORTANCE_LOW).apply {
                        setShowBadge(false)
                    },
                )
            }
            val to = SendKeeper.to
            return Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(if (to.isEmpty()) context.getString(R.string.sending) else context.getString(R.string.sending_to, to))
                .setContentIntent(
                    PendingIntent.getActivity(
                        context,
                        NOTIFICATION_ID,
                        Intent(context, MainActivity::class.java)
                            .setAction(Intent.ACTION_MAIN)
                            .addCategory(Intent.CATEGORY_LAUNCHER)
                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
                        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                    ),
                )
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setShowWhen(false)
                .setOngoing(true)
                .setProgress(0, 0, true)
                .build()
        }
    }
}

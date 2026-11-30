package com.claktory.app

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.service.notification.StatusBarNotification
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * A sound file in the system's media controls: the media notification
 * with its title, the playback service in the foreground while it plays,
 * and the notification's buttons coming back to the player. What the lock
 * screen and headphones show is checked by hand on a phone.
 */
@RunWith(AndroidJUnit4::class)
class SoundSessionTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val main = Handler(Looper.getMainLooper())
    private val notifications = context.getSystemService(NotificationManager::class.java)
    private val asked = mutableListOf<String>()
    private val controls = object : SoundControls {
        override fun resume(): Boolean = true.also { synchronized(asked) { asked += "resume" } }

        override fun pause() = synchronized(asked) { asked += "pause" }

        override fun seek(ms: Int) = synchronized(asked) { asked += "seek $ms" }

        override fun skip(deltaMs: Int) = synchronized(asked) { asked += "skip $deltaMs" }

        override fun stop() = synchronized(asked) { asked += "stop" }
    }
    private lateinit var session: SoundSession

    @Before
    fun setUp() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) grant(Manifest.permission.POST_NOTIFICATIONS)
        session = onMain { SoundSession(context).also { it.controls = controls } }
    }

    @After
    fun tearDown() {
        onMain { session.close() }
    }

    private fun <T> onMain(body: () -> T): T {
        var answer: Result<T>? = null
        val done = CountDownLatch(1)
        main.post {
            answer = runCatching(body)
            done.countDown()
        }
        assertTrue(done.await(20, TimeUnit.SECONDS))
        return answer!!.getOrThrow()
    }

    private fun shown(): StatusBarNotification? =
        notifications.activeNotifications.firstOrNull { it.id == SoundSession.NOTIFICATION_ID }

    private fun awaitShown(what: String, matches: (StatusBarNotification?) -> Boolean): StatusBarNotification? {
        val until = System.currentTimeMillis() + 10_000
        while (System.currentTimeMillis() < until) {
            val found = shown()
            if (matches(found)) return found
            Thread.sleep(50)
        }
        throw AssertionError("no $what: ${shown()?.notification}")
    }

    private fun awaitAsked(what: String) {
        val until = System.currentTimeMillis() + 10_000
        while (System.currentTimeMillis() < until) {
            if (synchronized(asked) { what in asked }) return
            Thread.sleep(50)
        }
        throw AssertionError("not asked to $what: ${synchronized(asked) { asked.toList() }}")
    }

    private fun press(notification: Notification, label: String) {
        val action = notification.actions.first { it.title == label }
        action.actionIntent.send()
    }

    @Test
    fun aPlayingFileShowsInTheForegroundWithItsTitleAndButtons() {
        onMain { session.show(NowPlaying("Song.mp3", "Files · Mac", 61_000, 1_000, playing = true, rate = 1f)) }
        val playing = awaitShown("media notification") { it != null && it.notification.flags and Notification.FLAG_FOREGROUND_SERVICE != 0 }!!
        val extras = playing.notification.extras
        assertEquals("Song.mp3", extras.getCharSequence(Notification.EXTRA_TITLE)?.toString())
        assertEquals("Files · Mac", extras.getCharSequence(Notification.EXTRA_TEXT)?.toString())
        assertTrue(extras.containsKey(Notification.EXTRA_MEDIA_SESSION))
        assertEquals(
            listOf("Back 15 seconds", "Pause", "Forward 15 seconds"),
            playing.notification.actions.map { it.title.toString() },
        )

        press(playing.notification, "Forward 15 seconds")
        awaitAsked("skip 15000")
        press(playing.notification, "Back 15 seconds")
        awaitAsked("skip -15000")
        press(playing.notification, "Pause")
        awaitAsked("pause")
    }

    @Test
    fun pausedItLeavesTheForegroundAndStaysToPlayOnFrom() {
        onMain { session.show(NowPlaying("Song.mp3", "", 61_000, 1_000, playing = true, rate = 1f)) }
        awaitShown("foreground") { it != null && it.notification.flags and Notification.FLAG_FOREGROUND_SERVICE != 0 }
        onMain { session.show(NowPlaying("Song.mp3", "", 61_000, 2_000, playing = false, rate = 1f)) }
        val paused = awaitShown("paused notification") {
            it != null && it.notification.flags and Notification.FLAG_FOREGROUND_SERVICE == 0 &&
                it.notification.actions.any { action -> action.title == "Play" }
        }!!
        press(paused.notification, "Play")
        awaitAsked("resume")
    }

    @Test
    fun swipingItAwayStopsTheFile() {
        onMain { session.show(NowPlaying("Song.mp3", "", 61_000, 1_000, playing = false, rate = 1f)) }
        val paused = awaitShown("paused notification") { it != null }!!
        paused.notification.deleteIntent.send()
        awaitAsked("stop")
    }

    @Test
    fun nothingPlayingShowsNothing() {
        onMain { session.show(NowPlaying("Song.mp3", "", 61_000, 1_000, playing = true, rate = 1f)) }
        awaitShown("media notification") { it != null }
        onMain { session.show(null) }
        awaitShown("no notification") { it == null }
        assertNull(shown())
    }
}

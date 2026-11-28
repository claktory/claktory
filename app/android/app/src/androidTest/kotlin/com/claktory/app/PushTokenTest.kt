package com.claktory.app

import android.Manifest
import android.os.Build
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.google.firebase.messaging.FirebaseMessaging
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Firebase hears of this phone only while it keeps a Claktory: with
 * notifications allowed, a phone that keeps none never turns Firebase's
 * auto-init on (which asking for a token does); keeping one through
 * factory/device turns it on, and keeping none again (Start over, or the
 * last Claktory removed) turns it off and deletes the token. Firebase's
 * config is the test build's made-up project, so no token ever comes;
 * auto-init, kept by Firebase on the phone, is what shows it was asked.
 */
@RunWith(AndroidJUnit4::class)
class PushTokenTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext

    private val messaging get() = FirebaseMessaging.getInstance()

    @Before
    fun setUp() {
        assumeTrue("Firebase and Google Play services", PushChannel.available(context))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) grant(Manifest.permission.POST_NOTIFICATIONS)
        assertTrue("notifications allowed", PushNotifications.allowed(context))
        messaging.isAutoInitEnabled = false
    }

    @After
    fun tearDown() {
        messaging.isAutoInitEnabled = false
    }

    private class Answer : MethodChannel.Result {
        val done = CountDownLatch(1)
        var code: String? = null

        override fun success(result: Any?) = done.countDown()

        override fun error(errorCode: String, errorMessage: String?, errorDetails: Any?) {
            code = errorCode
            done.countDown()
        }

        override fun notImplemented() {
            code = "not_implemented"
            done.countDown()
        }
    }

    private fun device(screen: Screen, method: String, arguments: Any? = null) {
        val answer = Answer()
        screen.onActivity { it.adapter(DeviceChannel::class.java)!!.onMethodCall(MethodCall(method, arguments), answer) }
        assertTrue("no answer to $method", answer.done.await(10, TimeUnit.SECONDS))
        assertEquals(null, answer.code)
        // connectionsKept runs on the main thread just after the answer.
        InstrumentationRegistry.getInstrumentation().waitForIdleSync()
    }

    private fun connections(current: String, saved: List<String>) =
        mapOf("current" to current, "saved" to saved, "keys" to emptyMap<String, String>(), "account" to emptyMap<String, String>())

    @Test
    fun aPhoneThatKeepsNoClaktoryNeverAsks() {
        Screen.launch().use { screen ->
            device(screen, "resetConnections")
            device(screen, "connections")
            device(screen, "setConnections", connections("", emptyList()))
            screen.onActivity { it.adapter(PushChannel::class.java)!!.onResume() }
        }
        assertFalse("Firebase was asked for a token", messaging.isAutoInitEnabled)
    }

    @Test
    fun theFirstClaktoryKeptAsksAndTheLastOneGoneForgets() {
        Screen.launch().use { screen ->
            device(screen, "resetConnections")
            device(screen, "setConnections", connections("code-a", listOf("code-a")))
            assertTrue("Firebase wasn't asked for a token", messaging.isAutoInitEnabled)

            device(screen, "setConnections", connections("", emptyList()))
            assertFalse("Firebase's auto-init is still on", messaging.isAutoInitEnabled)

            device(screen, "setConnections", connections("", listOf("code-b")))
            assertTrue(messaging.isAutoInitEnabled)
            device(screen, "resetConnections")
            assertFalse("Start over left Firebase's auto-init on", messaging.isAutoInitEnabled)
        }
    }
}

package com.claktory.app

import android.app.ActivityManager
import android.os.Build
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * factory/sending in the running app: a send in flight while the app
 * shows keeps it in the foreground (a short service), the sends finishing
 * or the app's screen going end it, and a send that starts after the
 * person left isn't kept. Android's own end after about 3 minutes is
 * called on the service directly; then nothing starts again until the
 * sends in flight are done. That a send then finishes with the network
 * of a phone left on its Home screen is checked by hand on Android 16.
 */
@RunWith(AndroidJUnit4::class)
class SendKeepAliveTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext

    @After
    fun tearDown() {
        instrumentation.runOnMainSync { SendKeeper.pending(context, 0, "") }
        waitFor { !serviceForeground() }
    }

    private fun pending(screen: Screen, count: Int, to: String = ""): Any? {
        var answer: Any? = "none"
        screen.onActivity {
            it.adapter(SendingChannel::class.java)!!.onMethodCall(
                MethodCall("pending", mapOf("count" to count, "to" to to)),
                object : MethodChannel.Result {
                    override fun success(result: Any?) { answer = result }
                    override fun error(code: String, message: String?, details: Any?) { answer = "error $code" }
                    override fun notImplemented() { answer = "notImplemented" }
                },
            )
        }
        return answer
    }

    @Suppress("DEPRECATION")
    private fun serviceForeground(): Boolean = context.getSystemService(ActivityManager::class.java)
        .getRunningServices(50)
        .any { it.service.className == SendService::class.java.name && it.foreground }

    private fun waitFor(ms: Long = 10_000, done: () -> Boolean): Boolean {
        val until = System.currentTimeMillis() + ms
        while (System.currentTimeMillis() < until) {
            if (done()) return true
            Thread.sleep(100)
        }
        return done()
    }

    @Test
    @SdkSuppress(minSdkVersion = Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    fun aSendInFlightKeepsTheAppInTheForegroundUntilItsDone() {
        Screen.launch().use { screen ->
            assertEquals(true, pending(screen, 1, "Bruno"))
            assertTrue("short service in the foreground", waitFor { serviceForeground() })
            assertEquals(true, pending(screen, 2, ""))
            assertEquals(false, pending(screen, 0))
            assertTrue("service gone", waitFor { !serviceForeground() })
        }
    }

    @Test
    @SdkSuppress(minSdkVersion = Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    fun theAppsScreenGoingEndsIt() {
        Screen.launch().use { screen ->
            assertEquals(true, pending(screen, 1))
            assertTrue(waitFor { serviceForeground() })
        }
        assertTrue("service gone with the engine", waitFor { !serviceForeground() })
        assertFalse(SendKeeper.running)
    }

    @Test
    @SdkSuppress(minSdkVersion = Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    fun onceAndroidEndsItNothingStartsUntilTheSendsAreDone() {
        Screen.launch().use { screen ->
            assertEquals(true, pending(screen, 1))
            assertTrue(waitFor { SendService.current != null && serviceForeground() })
            instrumentation.runOnMainSync { SendService.current!!.onTimeout(0) }
            assertTrue("ended by Android", waitFor { !serviceForeground() })
            assertEquals(false, pending(screen, 1))
            assertEquals(false, pending(screen, 2))
            assertFalse(serviceForeground())
            assertEquals(false, pending(screen, 0))
            assertEquals(true, pending(screen, 1))
            assertTrue("a new run of sends is kept again", waitFor { serviceForeground() })
        }
    }

    @Test
    @SdkSuppress(minSdkVersion = Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    fun aSendThatStartsAfterThePersonLeftIsntKept() {
        Screen.launch().use { screen ->
            screen.onActivity { it.moveTaskToBack(true) }
            assertTrue("left", waitFor { !Foreground.resumed })
            assertEquals(false, pending(screen, 1))
            assertFalse(waitFor(2_000) { serviceForeground() })
        }
    }

    @Test
    @SdkSuppress(maxSdkVersion = Build.VERSION_CODES.TIRAMISU)
    fun beforeAndroid14NothingIsKept() {
        Screen.launch().use { screen ->
            assertEquals(false, pending(screen, 1))
            assertFalse(waitFor(2_000) { serviceForeground() })
        }
    }
}

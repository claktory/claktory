package com.claktory.app

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.KeyguardManager
import android.os.Build
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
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
import java.util.Collections

/**
 * authenticateOwner on a phone: no screen lock is unavailable without a
 * prompt; with one, the system's prompt shows the reason, and only the
 * owner's PIN answers ok. Closing it, a second call while it's open, and
 * the app's screen going all answer cancelled. The PIN is set and cleared
 * through the shell's locksettings (Android 10+, where it can set one); a
 * fingerprint or face is checked by hand on a phone.
 */
@RunWith(AndroidJUnit4::class)
class OwnerAuthTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext
    private val keyguard = context.getSystemService(KeyguardManager::class.java)

    private val reason = "Approve the computer at 203.0.113.7 joining your account"

    @Before
    fun setUp() {
        assumeTrue("locksettings set-pin (Android 10+)", Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q)
        clearPin()
        assumeTrue("a phone with no screen lock of its own", !keyguard.isDeviceSecure)
    }

    @After
    fun tearDown() {
        instrumentation.shell("input keyevent KEYCODE_BACK")
        clearPin()
    }

    private fun setPin() {
        instrumentation.shell("locksettings set-pin $PIN")
        assertTrue("the PIN didn't take", keyguard.isDeviceSecure)
        // Setting a lock screen can lock the phone; the prompt needs it awake and open.
        instrumentation.shell("input keyevent KEYCODE_WAKEUP")
        instrumentation.shell("wm dismiss-keyguard")
    }

    private fun clearPin() {
        if (keyguard.isDeviceSecure) instrumentation.shell("locksettings clear --old $PIN")
    }

    private class Answers : MethodChannel.Result {
        val values: MutableList<Any?> = Collections.synchronizedList(mutableListOf())

        override fun success(result: Any?) {
            values += result
        }

        override fun error(errorCode: String, errorMessage: String?, errorDetails: Any?) {
            values += "error $errorCode"
        }

        override fun notImplemented() {
            values += "notImplemented"
        }

        fun await(count: Int = 1, ms: Long = 10_000): List<Any?> {
            val until = System.currentTimeMillis() + ms
            while (values.size < count && System.currentTimeMillis() < until) Thread.sleep(50)
            return values.toList()
        }
    }

    private fun ask(screen: Screen, arguments: Any?, answers: Answers = Answers()): Answers {
        screen.onActivity {
            it.adapter(DeviceChannel::class.java)!!.onMethodCall(MethodCall("authenticateOwner", arguments), answers)
        }
        return answers
    }

    /** Whether [text] is on screen, in any window (the prompt is the system's). */
    private fun showing(text: String, ms: Long = 5_000): Boolean {
        val ui = instrumentation.uiAutomation
        ui.serviceInfo = ui.serviceInfo.apply { flags = flags or AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS }
        val until = System.currentTimeMillis() + ms
        do {
            if (ui.windows.any { it.root?.findAccessibilityNodeInfosByText(text)?.isNotEmpty() == true }) return true
            Thread.sleep(250)
        } while (System.currentTimeMillis() < until)
        return false
    }

    @Test
    fun noScreenLockIsUnavailableWithoutAPrompt() {
        Screen.launch().use { screen ->
            assertEquals(listOf(OwnerAnswers.UNAVAILABLE), ask(screen, mapOf("reason" to reason)).await())
            assertFalse(showing(reason, ms = 1_000))
        }
    }

    @Test
    fun anEmptyReasonFailsWithoutAsking() {
        setPin()
        Screen.launch().use { screen ->
            assertEquals(listOf(OwnerAnswers.FAILED), ask(screen, mapOf("reason" to "")).await())
            assertEquals(listOf(OwnerAnswers.FAILED), ask(screen, null).await())
            assertFalse(showing(reason, ms = 1_000))
        }
    }

    @Test
    fun theOwnersPinAnswersOk() {
        setPin()
        Screen.launch().use { screen ->
            val answers = ask(screen, mapOf("reason" to reason))
            assertTrue("the prompt doesn't show the reason", showing(reason))
            assertTrue(answers.values.isEmpty())
            instrumentation.shell("input text $PIN")
            instrumentation.shell("input keyevent KEYCODE_ENTER")
            assertEquals(listOf(OwnerAnswers.OK), answers.await())
        }
    }

    @Test
    fun aWrongPinIsntTheOwner() {
        setPin()
        Screen.launch().use { screen ->
            val answers = ask(screen, mapOf("reason" to reason))
            assertTrue(showing(reason))
            instrumentation.shell("input text 9999")
            instrumentation.shell("input keyevent KEYCODE_ENTER")
            Thread.sleep(1_500)
            assertTrue("a wrong PIN answered ${answers.values}", answers.values.none { it == OwnerAnswers.OK })
            instrumentation.shell("input keyevent KEYCODE_BACK")
            assertEquals(listOf(OwnerAnswers.CANCELLED), answers.await())
        }
    }

    @Test
    fun closingThePromptIsCancelled() {
        setPin()
        Screen.launch().use { screen ->
            val answers = ask(screen, mapOf("reason" to reason))
            assertTrue(showing(reason))
            instrumentation.shell("input keyevent KEYCODE_BACK")
            assertEquals(listOf(OwnerAnswers.CANCELLED), answers.await())
        }
    }

    @Test
    fun aSecondCallWhileOneIsOpenIsCancelledAndTheFirstGoesOn() {
        setPin()
        Screen.launch().use { screen ->
            val first = ask(screen, mapOf("reason" to reason))
            assertTrue(showing(reason))
            assertEquals(listOf(OwnerAnswers.CANCELLED), ask(screen, mapOf("reason" to "approve something else")).await())
            assertTrue(first.values.isEmpty())
            instrumentation.shell("input text $PIN")
            instrumentation.shell("input keyevent KEYCODE_ENTER")
            assertEquals(listOf(OwnerAnswers.OK), first.await())
        }
    }

    @Test
    fun theAppsScreenGoingCancelsThePrompt() {
        setPin()
        val answers: Answers
        Screen.launch().use { screen ->
            answers = ask(screen, mapOf("reason" to reason))
            assertTrue(showing(reason))
        }
        assertEquals(listOf(OwnerAnswers.CANCELLED), answers.await())
        assertFalse("the prompt outlived the app's screen", showing(reason, ms = 1_000))
    }

    private companion object {
        const val PIN = "1357"
    }
}

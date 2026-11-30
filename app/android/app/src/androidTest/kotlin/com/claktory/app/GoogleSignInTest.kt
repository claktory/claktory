package com.claktory.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URLDecoder
import java.security.MessageDigest
import java.util.Collections
import kotlin.concurrent.thread

/**
 * Sign in with Google for an organization, through the phone's browser:
 * a stand-in issuer on this phone's loopback (a debug build takes one) as
 * Google's two endpoints, Chrome's Custom Tab as the page, and the app's
 * own listener taking the answer. Needs a browser that takes Custom Tabs
 * (Chrome on the emulator), past its first-run screens.
 */
@RunWith(AndroidJUnit4::class)
class GoogleSignInTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext

    /** What the stand-in issuer's authorize page does with a request. */
    private enum class Page { CODE, DECLINE, WAIT }

    @Volatile private var page = Page.CODE
    private val authorized = Collections.synchronizedList(mutableListOf<Map<String, String>>())
    private val exchanged = Collections.synchronizedList(mutableListOf<Map<String, String>>())
    private lateinit var issuer: ServerSocket

    private val base get() = "http://127.0.0.1:${issuer.localPort}"

    private fun form(raw: String) = raw.split('&').filter { it.isNotEmpty() }.associate {
        URLDecoder.decode(it.substringBefore('='), "UTF-8") to URLDecoder.decode(it.substringAfter('=', ""), "UTF-8")
    }

    @Before
    fun startIssuer() {
        assumeTrue("a browser that takes Custom Tabs", androidx.browser.customtabs.CustomTabsClient.getPackageName(context, null) != null)
        issuer = ServerSocket(0, 10, InetAddress.getByName("127.0.0.1"))
        thread(isDaemon = true) {
            while (true) {
                val socket = runCatching { issuer.accept() }.getOrNull() ?: break
                // One thread each: Chrome may open a connection it sends nothing on.
                thread(isDaemon = true) { serve(socket) }
            }
        }
    }

    private fun serve(socket: java.net.Socket) {
        // A connection that never sends its request just ends.
        runCatching {
            socket.use {
                it.soTimeout = 10_000
                val input = it.getInputStream().bufferedReader(Charsets.ISO_8859_1)
                val line = input.readLine().orEmpty().split(' ')
                var length = 0
                var header = input.readLine()
                while (!header.isNullOrEmpty()) {
                    if (header.startsWith("Content-Length:", ignoreCase = true)) length = header.substringAfter(':').trim().toInt()
                    header = input.readLine()
                }
                val target = line.getOrElse(1) { "" }
                val (head, body) = when {
                    line[0] == "GET" && target.startsWith("/authorize?") -> {
                        val asked = form(target.substringAfter('?'))
                        authorized += asked
                        val back = asked["redirect_uri"] + "?state=" + asked["state"]
                        when (page) {
                            Page.CODE -> "302 Found\r\nLocation: $back&code=c0de" to ""
                            Page.DECLINE -> "302 Found\r\nLocation: $back&error=access_denied" to ""
                            Page.WAIT -> "200 OK\r\nContent-Type: text/html" to "<p>waiting</p>"
                        }
                    }
                    line[0] == "POST" && target == "/token" -> {
                        exchanged += form(CharArray(length).also { chars -> input.read(chars) }.concatToString())
                        "200 OK\r\nContent-Type: application/json" to
                            """{"access_token":"ya29.fixture","id_token":"eyJ.id.fixture","expires_in":3599}"""
                    }
                    else -> "404 Not Found" to ""
                }
                val whole = "HTTP/1.1 $head\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n$body"
                it.getOutputStream().write(whole.toByteArray())
            }
        }
    }

    @After
    fun stopIssuer() {
        if (::issuer.isInitialized) issuer.close()
    }

    private fun waitFor(what: String, seconds: Int = 30, check: () -> Boolean) {
        val until = System.currentTimeMillis() + seconds * 1000L
        while (System.currentTimeMillis() < until) {
            if (check()) return
            Thread.sleep(100)
        }
        throw AssertionError("no $what within $seconds s")
    }

    /** Calls the adapter; its answers come into the list as they come. */
    private fun call(screen: Screen, method: String, arguments: Any?): List<Any?> {
        val answers = Collections.synchronizedList(mutableListOf<Any?>())
        screen.onActivity {
            it.adapter(GoogleSignIn::class.java)!!.onMethodCall(
                MethodCall(method, arguments),
                object : MethodChannel.Result {
                    override fun success(result: Any?) {
                        answers += result
                    }

                    override fun error(code: String, message: String?, details: Any?) {
                        answers += "error $code"
                    }

                    override fun notImplemented() {
                        answers += "notImplemented"
                    }
                },
            )
        }
        return answers
    }

    private fun signIn(screen: Screen, clientSecret: String? = null) = call(
        screen,
        "idToken",
        mapOf(
            "clientId" to "claktory-qa.apps.googleusercontent.com",
            "authorize" to "$base/authorize",
            "token" to "$base/token",
            "nonce" to "n0nce",
            "clientSecret" to clientSecret,
        ),
    )

    private fun appOnScreen(screen: Screen): Boolean {
        var resumed = false
        screen.onActivity {
            resumed = ActivityLifecycleMonitorRegistry.getInstance().getLifecycleStageOf(it) == Stage.RESUMED
        }
        return resumed
    }

    @Test
    fun aSignInThroughTheBrowserGivesBackOnlyTheIdToken() {
        Screen.launch().use { screen ->
            val answers = signIn(screen, clientSecret = "desktop-secret-fixture")
            waitFor("the answer") { answers.isNotEmpty() }
            assertEquals(listOf<Any?>("eyJ.id.fixture"), answers.toList())
            waitFor("the app back over the page") { appOnScreen(screen) }
        }
        val asked = authorized.single()
        val sent = exchanged.single()
        assertEquals("c0de", sent["code"])
        assertEquals(asked["redirect_uri"], sent["redirect_uri"])
        assertEquals("desktop-secret-fixture", sent["client_secret"])
        assertNull(asked["client_secret"])
        val challenge = android.util.Base64.encodeToString(
            MessageDigest.getInstance("SHA-256").digest(sent["code_verifier"]!!.toByteArray()),
            android.util.Base64.URL_SAFE or android.util.Base64.NO_PADDING or android.util.Base64.NO_WRAP,
        )
        assertEquals(asked["code_challenge"], challenge)
        assertEquals("select_account", asked["prompt"])
    }

    /**
     * claktory-qa's QA issuer (`qa-oidc --redirect-uri
     * http://127.0.0.1:0/oauth2redirect`), reached through `adb reverse`,
     * when the run names it: `-e qaIssuer http://127.0.0.1:PORT`.
     */
    @Test
    fun aSignInWithTheQaIssuerGivesItsIdTokenForThisNonce() {
        val qa = InstrumentationRegistry.getArguments().getString("qaIssuer")
        assumeTrue("a QA issuer named for the run", qa != null)
        Screen.launch().use { screen ->
            val answers = call(
                screen,
                "idToken",
                mapOf(
                    "clientId" to "claktory-qa.apps.googleusercontent.com",
                    "authorize" to "$qa/authorize",
                    "token" to "$qa/token",
                    "nonce" to "n0nce-qa",
                ),
            )
            waitFor("the answer") { answers.isNotEmpty() }
            val token = answers.single() as String
            val claims = org.json.JSONObject(
                String(android.util.Base64.decode(token.split('.')[1], android.util.Base64.URL_SAFE or android.util.Base64.NO_PADDING)),
            )
            assertEquals("n0nce-qa", claims.getString("nonce"))
            assertEquals("claktory-qa.apps.googleusercontent.com", claims.getString("aud"))
            waitFor("the app back over the page") { appOnScreen(screen) }
        }
    }

    @Test
    fun sayingNoOnGooglesPageCancels() {
        page = Page.DECLINE
        Screen.launch().use { screen ->
            val answers = signIn(screen)
            waitFor("the answer") { answers.isNotEmpty() }
            assertEquals(listOf<Any?>("error cancelled"), answers.toList())
            waitFor("the app back over the page") { appOnScreen(screen) }
        }
        assertEquals(emptyList<Any>(), exchanged.toList())
    }

    @Test
    fun closingGooglesPageCancels() {
        page = Page.WAIT
        Screen.launch().use { screen ->
            val answers = signIn(screen)
            waitFor("the page asked for") { authorized.isNotEmpty() }
            waitFor("the page on screen") { !appOnScreen(screen) }
            instrumentation.shell("input keyevent KEYCODE_BACK")
            waitFor("the answer") { answers.isNotEmpty() }
            assertEquals(listOf<Any?>("error cancelled"), answers.toList())
        }
    }

    @Test
    fun theAppsCancelClosesThePageAndASecondSignInMeanwhileIsBusy() {
        page = Page.WAIT
        Screen.launch().use { screen ->
            val answers = signIn(screen)
            waitFor("the page asked for") { authorized.isNotEmpty() }
            waitFor("the page on screen") { !appOnScreen(screen) }
            val second = signIn(screen)
            waitFor("the second's answer") { second.isNotEmpty() }
            assertEquals(listOf<Any?>("error busy"), second.toList())
            val cancelled = call(screen, "cancel", null)
            waitFor("the answers") { answers.isNotEmpty() && cancelled.isNotEmpty() }
            assertEquals(listOf<Any?>("error cancelled"), answers.toList())
            assertEquals(listOf<Any?>(null), cancelled.toList())
            waitFor("the app back over the page") { appOnScreen(screen) }
        }
    }
}

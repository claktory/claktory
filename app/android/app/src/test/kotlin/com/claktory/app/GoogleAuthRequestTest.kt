package com.claktory.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.net.InetAddress
import java.net.Socket
import java.net.URI
import java.net.URLDecoder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Sign in with Google (GoogleSignIn.kt): Google's page asked for the code
 * with PKCE and the organization's nonce, the answer taken only for this
 * sign-in, and the code exchanged for the ID token alone.
 */
class GoogleAuthRequestTest {
    private val google = "123-abc.apps.googleusercontent.com"
    private val tokenUrl = GoogleAuthRequest.GOOGLE_TOKEN
    private val authorizeUrl = GoogleAuthRequest.GOOGLE_AUTHORIZE

    private fun request(
        loginHint: String? = null,
        verifier: String? = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        state: String? = "s1",
        port: Int = 41234,
    ) = GoogleAuthRequest.make(
        clientId = google, authorize = authorizeUrl, token = tokenUrl, nonce = "n0nce", loginHint = loginHint,
        port = port, testBuild = false, verifier = verifier, state = state,
    )

    private fun query(url: String): Map<String, String> =
        URI(url).rawQuery.split('&').associate {
            URLDecoder.decode(it.substringBefore('='), "UTF-8") to URLDecoder.decode(it.substringAfter('='), "UTF-8")
        }

    @Test
    fun aReleaseBuildGoesOnlyToGooglesOwnPages() {
        val qa = "http://127.0.0.1:19050/authorize" to "http://127.0.0.1:19050/token"
        val elsewhere = "https://evil.example/authorize" to "https://evil.example/token"
        assertTrue(GoogleAuthRequest.allowed(authorizeUrl, tokenUrl, testBuild = false))
        assertFalse(GoogleAuthRequest.allowed(qa.first, qa.second, testBuild = false))
        assertFalse(GoogleAuthRequest.allowed(elsewhere.first, elsewhere.second, testBuild = false))
        assertFalse(GoogleAuthRequest.allowed(authorizeUrl, elsewhere.second, testBuild = false))
        assertFalse(GoogleAuthRequest.allowed("$authorizeUrl?x=1", tokenUrl, testBuild = false))
        // A debug build also takes the QA issuer on this phone, never plain
        // http elsewhere, nor a page with someone's credentials in it.
        assertTrue(GoogleAuthRequest.allowed(qa.first, qa.second, testBuild = true))
        assertTrue(GoogleAuthRequest.allowed(elsewhere.first, elsewhere.second, testBuild = true))
        assertFalse(GoogleAuthRequest.allowed("http://example.com/authorize", qa.second, testBuild = true))
        assertFalse(GoogleAuthRequest.allowed("http://10.0.2.2:19050/authorize", qa.second, testBuild = true))
        assertFalse(GoogleAuthRequest.allowed("ftp://127.0.0.1/authorize", qa.second, testBuild = true))
        assertFalse(GoogleAuthRequest.allowed("https://me:pw@evil.example/authorize", qa.second, testBuild = true))
    }

    @Test
    fun noRandomnessNoSignIn() {
        assertNull(request(verifier = null))
        assertNull(request(state = null))
    }

    @Test
    fun aClientANonceAndAPortAreNeeded() {
        val make = { clientId: String?, nonce: String?, port: Int ->
            GoogleAuthRequest.make(clientId, authorizeUrl, tokenUrl, nonce, null, port, testBuild = false)
        }
        assertNotNull(make(google, "n", 41234))
        assertNull(make(null, "n", 41234))
        assertNull(make("", "n", 41234))
        assertNull(make("evil&redirect_uri=x", "n", 41234))
        assertNull(make(google, "", 41234))
        assertNull(make(google, null, 41234))
        assertNull(make(google, "n", 0))
        assertNull(GoogleAuthRequest.make(google, "http://accounts.google.com/auth", tokenUrl, "n", null, 41234, testBuild = false))
    }

    @Test
    fun googlesPageIsAskedForACodeWithPkceAndTheNonce() {
        val request = request(loginHint = "cto@urcompany.com")!!
        val asked = query(request.url)
        assertEquals("accounts.google.com", URI(request.url).host)
        assertEquals(google, asked["client_id"])
        assertEquals("http://127.0.0.1:41234/oauth2redirect", asked["redirect_uri"])
        assertEquals("code", asked["response_type"])
        assertEquals("openid email", asked["scope"])
        assertEquals("n0nce", asked["nonce"])
        assertEquals("s1", asked["state"])
        assertEquals("cto@urcompany.com", asked["login_hint"])
        // A hint only fills in the chooser: the person still picks the
        // account, and nothing is asked that lasts past this sign-in.
        assertEquals("select_account", asked["prompt"])
        assertNull(asked["access_type"])
        assertEquals("S256", asked["code_challenge_method"])
        // RFC 7636's own example.
        assertEquals("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM", asked["code_challenge"])
        assertNull(query(request()!!.url)["login_hint"])
        assertNull(query(request(loginHint = "")!!.url)["login_hint"])
    }

    @Test
    fun aTestIssuersOwnQueryIsKept() {
        val request = GoogleAuthRequest.make(
            google, "http://127.0.0.1:19050/authorize?tenant=qa", "http://127.0.0.1:19050/token", "n", null, 41234,
            testBuild = true,
        )!!
        assertTrue(request.url.startsWith("http://127.0.0.1:19050/authorize?tenant=qa&client_id="))
    }

    @Test
    fun eachSignInHasItsOwnVerifierAndState() {
        val one = GoogleAuthRequest.make(google, authorizeUrl, tokenUrl, "n", null, 41234, testBuild = false)!!
        val two = GoogleAuthRequest.make(google, authorizeUrl, tokenUrl, "n", null, 41234, testBuild = false)!!
        assertNotEquals(one.verifier, two.verifier)
        assertNotEquals(one.state, two.state)
        assertTrue(one.verifier.length >= 43)
    }

    @Test
    fun theAnswerCountsOnlyForThisSignIn() {
        val request = request()!!
        assertEquals(GoogleAuthRequest.Answer.Code("c0de"), request.answer("/oauth2redirect?state=s1&code=c0de"))
        assertEquals(GoogleAuthRequest.Answer.Code("4/c+de"), request.answer("/oauth2redirect?state=s1&code=4%2Fc%2Bde"))
        for (stray in listOf(
            "/oauth2redirect?state=other&code=c0de",
            "/oauth2redirect?code=c0de",
            "/oauth2redirect?state=s1&state=other&code=c0de",
            "/oauth2redirect?state=other&error=access_denied",
            "/other?state=s1&code=c0de",
            "/favicon.ico",
            "/",
        )) {
            assertEquals(stray, GoogleAuthRequest.Answer.Stray, request.answer(stray))
        }
        assertEquals(GoogleAuthRequest.Answer.Declined, request.answer("/oauth2redirect?state=s1&error=access_denied"))
        assertEquals(
            GoogleAuthRequest.Answer.Failed("Google said invalid_request."),
            request.answer("/oauth2redirect?state=s1&error=invalid_request"),
        )
        assertEquals(GoogleAuthRequest.Answer.Failed("Google's answer had no code."), request.answer("/oauth2redirect?state=s1"))
    }

    @Test
    fun theCodeIsExchangedWithTheVerifier() {
        val form = request()!!.exchange("4/c+de").split('&').associate {
            it.substringBefore('=') to URLDecoder.decode(it.substringAfter('='), "UTF-8")
        }
        assertEquals(
            mapOf(
                "code" to "4/c+de",
                "client_id" to google,
                "redirect_uri" to "http://127.0.0.1:41234/oauth2redirect",
                "grant_type" to "authorization_code",
                "code_verifier" to "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            ),
            form,
        )
    }

    @Test
    fun aDesktopClientsSecretGoesOnlyIntoTheExchange() {
        val make = { secret: String? ->
            GoogleAuthRequest.make(
                google, authorizeUrl, tokenUrl, "n", null, 41234, clientSecret = secret, testBuild = false,
                verifier = "v".repeat(43), state = "s1",
            )!!
        }
        val withSecret = make("desktop-secret-fixture")
        assertTrue(withSecret.exchange("c").split('&').contains("client_secret=desktop-secret-fixture"))
        assertFalse(withSecret.url.contains("desktop-secret"))
        assertFalse(withSecret.toString().contains("desktop-secret"))
        assertFalse(make(null).exchange("c").contains("client_secret"))
        assertFalse(make("").exchange("c").contains("client_secret"))
    }

    @Test
    fun onlyTheIdTokenComesBack() {
        val answered = GoogleAuthRequest.idToken(200, """{"access_token":"ya29","id_token":"eyJ.id.tok","expires_in":3599}""")
        assertEquals("eyJ.id.tok", answered.getOrNull())
        assertEquals(
            "Google refused the sign-in: Malformed auth code.",
            GoogleAuthRequest.idToken(400, """{"error":"invalid_grant","error_description":"Malformed auth code."}""")
                .exceptionOrNull()?.message,
        )
        assertEquals(
            "Google refused the sign-in: invalid_grant",
            GoogleAuthRequest.idToken(400, """{"error":"invalid_grant"}""").exceptionOrNull()?.message,
        )
        assertEquals("Google's sign-in answered 502.", GoogleAuthRequest.idToken(502, "<html>").exceptionOrNull()?.message)
        // An answer without an ID token is no sign-in, whatever else it holds.
        assertEquals(
            "Google's sign-in answered 200.",
            GoogleAuthRequest.idToken(200, """{"access_token":"ya29"}""").exceptionOrNull()?.message,
        )
    }

    @Test
    fun theRequestLineIsReadAndItsHeadersDropped() {
        fun target(raw: String) = GoogleLoopback.requestTarget(ByteArrayInputStream(raw.toByteArray()))
        assertEquals(
            "/oauth2redirect?state=s1&code=c",
            target("GET /oauth2redirect?state=s1&code=c HTTP/1.1\r\nHost: 127.0.0.1:41234\r\nUser-Agent: x\r\n\r\n"),
        )
        assertNull(target("POST /oauth2redirect?state=s1 HTTP/1.1\r\n\r\n"))
        assertNull(target("GET http://evil/oauth2redirect HTTP/1.1\r\n\r\n"))
        assertNull(target("GET /oauth2redirect HTTP/1.1\r\nHost: x\r\n"))
        assertNull(target("GET /x HTTP/1.1\r\n" + "X: " + "a".repeat(20_000) + "\r\n\r\n"))
    }

    private fun get(port: Int, target: String): String =
        Socket(InetAddress.getByName("127.0.0.1"), port).use { socket ->
            socket.getOutputStream().write("GET $target HTTP/1.1\r\nHost: 127.0.0.1:$port\r\n\r\n".toByteArray())
            socket.getInputStream().readBytes().toString(Charsets.UTF_8)
        }

    @Test
    fun aStrayRequestFirstThenTheRightCallbackCompletesTheSignIn() {
        GoogleLoopback().use { loopback ->
            val request = request(port = loopback.port)!!
            val done = CountDownLatch(1)
            val answers = mutableListOf<GoogleAuthRequest.Answer>()
            loopback.start(check = request::answer) { answers += it; done.countDown() }
            val stray = get(loopback.port, "/oauth2redirect?state=guess&code=planted")
            assertTrue(stray, stray.startsWith("HTTP/1.1 400 "))
            assertEquals(1L, done.count)
            val right = get(loopback.port, "/oauth2redirect?state=s1&code=c0de")
            assertTrue(done.await(5, TimeUnit.SECONDS))
            assertEquals(listOf<GoogleAuthRequest.Answer>(GoogleAuthRequest.Answer.Code("c0de")), answers)
            // The browser is sent back to the app with that line only: no
            // code, no redirect onwards.
            assertTrue(right.startsWith("HTTP/1.1 200 "))
            assertEquals(GoogleLoopback.PAGE, right.substringAfter("\r\n\r\n"))
            assertFalse(right.contains("c0de"))
            assertFalse(right.contains("Location:", ignoreCase = true))
        }
    }

    @Test
    fun theListenerStopsAfterItsRequestsRunOut() {
        GoogleLoopback(maxRequests = 2).use { loopback ->
            val request = request(port = loopback.port)!!
            val done = CountDownLatch(1)
            var answer: GoogleAuthRequest.Answer? = null
            loopback.start(check = request::answer) { answer = it; done.countDown() }
            repeat(2) { get(loopback.port, "/oauth2redirect?state=guess$it&code=x") }
            runCatching { get(loopback.port, "/oauth2redirect?state=guess&code=x") }
            assertTrue(done.await(5, TimeUnit.SECONDS))
            assertTrue(answer is GoogleAuthRequest.Answer.Failed)
            // The right callback now finds nothing listening, or is refused.
            val late = runCatching { get(loopback.port, "/oauth2redirect?state=s1&code=c0de") }.getOrDefault("")
            assertFalse(late.startsWith("HTTP/1.1 200 "))
        }
    }

    @Test
    fun theListenerStopsWhenItsTimeRunsOut() {
        GoogleLoopback(lifetimeMillis = 200).use { loopback ->
            val done = CountDownLatch(1)
            var answer: GoogleAuthRequest.Answer? = null
            loopback.start(check = request(port = loopback.port)!!::answer) { answer = it; done.countDown() }
            assertTrue(done.await(5, TimeUnit.SECONDS))
            assertEquals(GoogleAuthRequest.Answer.Failed("Sign in with Google took too long. Try again."), answer)
        }
    }

    @Test
    fun closingTheListenerAnswersNothing() {
        val loopback = GoogleLoopback()
        val done = CountDownLatch(1)
        loopback.start(check = request(port = loopback.port)!!::answer) { done.countDown() }
        loopback.close()
        assertFalse(done.await(300, TimeUnit.MILLISECONDS))
    }

    @Test
    fun theListenerIsOnLoopbackOnly() {
        GoogleLoopback().use { loopback ->
            assertTrue(loopback.address.isLoopbackAddress)
            assertEquals("127.0.0.1", loopback.address.hostAddress)
        }
    }
}

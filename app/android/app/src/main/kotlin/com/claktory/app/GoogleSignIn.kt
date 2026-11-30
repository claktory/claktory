package com.claktory.app

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.URI
import java.net.URL
import java.net.URLDecoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.io.encoding.Base64

/**
 * One sign-in's request: what goes to Google's page, and what its answer
 * must hold. The answer comes back to [redirect], a listener on this
 * phone's own loopback address, as a desktop app's does: Google no longer
 * sends a phone's sign-in to an app's own scheme.
 */
class GoogleAuthRequest private constructor(
    val clientId: String,
    private val clientSecret: String?,
    val authorize: String,
    val token: String,
    val nonce: String,
    val loginHint: String?,
    val verifier: String,
    val state: String,
    val redirect: String,
) {
    /**
     * Google's page: the code, for identity and email only, bound to this
     * sign-in's nonce; the account picker, so another account can be chosen.
     */
    val url: String
        get() {
            val asked = listOfNotNull(
                "client_id" to clientId,
                "redirect_uri" to redirect,
                "response_type" to "code",
                "scope" to "openid email",
                "code_challenge" to challenge,
                "code_challenge_method" to "S256",
                "state" to state,
                "nonce" to nonce,
                "prompt" to "select_account",
                loginHint?.let { "login_hint" to it },
            ).joinToString("&") { (name, value) -> "$name=${encoded(value)}" }
            val separator = if (URI(authorize).rawQuery.isNullOrEmpty()) "?" else "&"
            return authorize + separator + asked
        }

    val challenge: String get() = base64url(MessageDigest.getInstance("SHA-256").digest(verifier.toByteArray()))

    sealed interface Answer {
        data class Code(val code: String) : Answer
        data object Declined : Answer
        data class Failed(val message: String) : Answer

        /** Not this sign-in's answer: refused, and the wait goes on. */
        data object Stray : Answer
    }

    /**
     * What the request for [target] (a request line's path and query)
     * answered: the code, only for this sign-in (its path and state);
     * declined when the person said no on Google's page.
     */
    fun answer(target: String): Answer {
        if (target.substringBefore('?') != CALLBACK_PATH) return Answer.Stray
        val fields = query(target.substringAfter('?', "")) ?: return Answer.Stray
        val back = fields["state"] ?: return Answer.Stray
        if (!MessageDigest.isEqual(back.toByteArray(), state.toByteArray())) return Answer.Stray
        fields["error"]?.let { error ->
            return if (error == "access_denied") Answer.Declined else Answer.Failed("Google said $error.")
        }
        val code = fields["code"]
        if (code.isNullOrEmpty()) return Answer.Failed("Google's answer had no code.")
        return Answer.Code(code)
    }

    /**
     * The code's exchange for the tokens, with this sign-in's verifier, as
     * a form body; with the client's secret when it has one (a desktop
     * client's, public by Google's own account of it, yet never shown).
     */
    fun exchange(code: String): String = listOfNotNull(
        "code" to code,
        "client_id" to clientId,
        clientSecret?.let { "client_secret" to it },
        "redirect_uri" to redirect,
        "grant_type" to "authorization_code",
        "code_verifier" to verifier,
    ).joinToString("&") { (name, value) -> "$name=${encoded(value)}" }

    companion object {
        const val GOOGLE_AUTHORIZE = "https://accounts.google.com/o/oauth2/v2/auth"
        const val GOOGLE_TOKEN = "https://oauth2.googleapis.com/token"
        const val CALLBACK_PATH = "/oauth2redirect"

        private val random: SecureRandom? = runCatching { SecureRandom() }.getOrNull()

        /**
         * The request, or null when it can't be made safely: no client or
         * nonce, a page other than Google's own ([allowed]), or no
         * randomness for the verifier and state.
         */
        fun make(
            clientId: String?,
            authorize: String?,
            token: String?,
            nonce: String?,
            loginHint: String?,
            port: Int,
            clientSecret: String? = null,
            testBuild: Boolean = BuildConfig.DEBUG,
            verifier: String? = random(),
            state: String? = random(),
        ): GoogleAuthRequest? {
            if (clientId == null || !clientIdShape.matches(clientId)) return null
            if (nonce.isNullOrEmpty() || authorize == null || token == null) return null
            if (!allowed(authorize, token, testBuild)) return null
            if (verifier == null || state == null || port !in 1..65535) return null
            return GoogleAuthRequest(
                clientId = clientId,
                clientSecret = clientSecret?.takeIf { it.isNotEmpty() },
                authorize = authorize,
                token = token,
                nonce = nonce,
                loginHint = loginHint?.takeIf { it.isNotEmpty() },
                verifier = verifier,
                state = state,
                redirect = "http://127.0.0.1:$port$CALLBACK_PATH",
            )
        }

        private val clientIdShape = Regex("[A-Za-z0-9._-]{1,256}")

        /**
         * Where the sign-in may go: Google's own pages, whatever was asked;
         * a test build also any https page, or the QA issuer on this phone's
         * loopback (plain http).
         */
        fun allowed(authorize: String, token: String, testBuild: Boolean): Boolean {
            if (!testBuild) return authorize == GOOGLE_AUTHORIZE && token == GOOGLE_TOKEN
            return reachable(authorize) && reachable(token)
        }

        private fun reachable(address: String): Boolean {
            val uri = runCatching { URI(address) }.getOrNull() ?: return false
            if (uri.rawUserInfo != null || uri.host.isNullOrEmpty()) return false
            return uri.scheme == "https" || uri.scheme == "http" && uri.host in setOf("127.0.0.1", "localhost")
        }

        /** 32 random bytes, base64url; null when the system has no secure randomness to give. */
        fun random(): String? {
            val source = random ?: return null
            val bytes = ByteArray(32)
            return runCatching { source.nextBytes(bytes) }.map { base64url(bytes) }.getOrNull()
        }

        /** The ID token in the token endpoint's answer, or why there's none. */
        fun idToken(status: Int, body: String): Result<String> {
            val json = runCatching { JSONObject(body) }.getOrNull()
            val token = json?.optString("id_token").orEmpty()
            if (status == 200 && token.isNotEmpty()) return Result.success(token)
            val said = json?.optString("error_description")?.takeIf { it.isNotEmpty() }
                ?: json?.optString("error")?.takeIf { it.isNotEmpty() }
            return Result.failure(
                GoogleSignInFailure(said?.let { "Google refused the sign-in: $it" } ?: "Google's sign-in answered $status."),
            )
        }

        /** The query's fields, or null when one comes twice (an answer that can't be read one way). */
        private fun query(raw: String): Map<String, String>? {
            val fields = mutableMapOf<String, String>()
            for (part in raw.split('&')) {
                if (part.isEmpty()) continue
                val name = decoded(part.substringBefore('=')) ?: return null
                val value = decoded(part.substringAfter('=', "")) ?: return null
                if (fields.put(name, value) != null) return null
            }
            return fields
        }

        private fun decoded(text: String): String? = runCatching { URLDecoder.decode(text, "UTF-8") }.getOrNull()

        private fun encoded(value: String): String = buildString {
            for (byte in value.toByteArray()) {
                val c = byte.toInt().toChar()
                if (c in 'A'..'Z' || c in 'a'..'z' || c in '0'..'9' || c in "-._~") {
                    append(c)
                } else {
                    append('%').append("%02X".format(byte.toInt() and 0xFF))
                }
            }
        }

        fun base64url(bytes: ByteArray): String = Base64.UrlSafe.encode(bytes).trimEnd('=')
    }
}

class GoogleSignInFailure(message: String) : Exception(message)

/**
 * The loopback listener a sign-in's answer comes back to: on 127.0.0.1
 * only, on a port the system picks. Other apps on the phone can reach it
 * too, so a request that isn't this sign-in's answer is refused and the
 * wait goes on, for at most [maxRequests] requests and [lifetimeMillis];
 * the browser that brings the answer gets only a line sending the person
 * back to the app.
 */
class GoogleLoopback(
    private val lifetimeMillis: Long = 5 * 60 * 1000L,
    private val maxRequests: Int = 20,
) : AutoCloseable {
    private val server = ServerSocket(0, 8, InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1)))
    private val over = AtomicBoolean(false)
    private val requests = AtomicInteger(0)

    val port: Int get() = server.localPort

    val address: InetAddress get() = server.inetAddress

    /**
     * Waits on a thread of its own: each request's target goes to [check],
     * and the first that isn't [GoogleAuthRequest.Answer.Stray] goes to
     * [done], once. Running out of time or requests is a failure; closing
     * the listener answers nothing.
     */
    fun start(check: (String) -> GoogleAuthRequest.Answer, done: (GoogleAuthRequest.Answer) -> Unit) {
        val deadline = System.currentTimeMillis() + lifetimeMillis
        Thread({
            try {
                while (!over.get()) {
                    val left = deadline - System.currentTimeMillis()
                    if (left <= 0) break
                    server.soTimeout = left.toInt()
                    val socket = server.accept()
                    if (requests.incrementAndGet() > maxRequests) {
                        socket.close()
                        break
                    }
                    Thread({ serve(socket, check, done) }, "google-sign-in-request").start()
                }
                finish(GoogleAuthRequest.Answer.Failed("Sign in with Google took too long. Try again."), done)
            } catch (_: SocketTimeoutException) {
                finish(GoogleAuthRequest.Answer.Failed("Sign in with Google took too long. Try again."), done)
            } catch (_: IOException) {
                // Closed: whoever closed it answered already.
            }
        }, "google-sign-in").start()
    }

    private fun serve(socket: Socket, check: (String) -> GoogleAuthRequest.Answer, done: (GoogleAuthRequest.Answer) -> Unit) {
        socket.use {
            try {
                it.soTimeout = 10_000
                val target = requestTarget(it.getInputStream())
                val answer = target?.let(check) ?: GoogleAuthRequest.Answer.Stray
                if (answer == GoogleAuthRequest.Answer.Stray || over.get()) {
                    respond(it.getOutputStream(), "400 Bad Request", "")
                    return
                }
                respond(it.getOutputStream(), "200 OK", PAGE)
                finish(answer, done)
            } catch (_: IOException) {
                // A request that never came whole: nothing to answer.
            }
        }
    }

    private fun finish(answer: GoogleAuthRequest.Answer, done: (GoogleAuthRequest.Answer) -> Unit) {
        if (!over.compareAndSet(false, true)) return
        runCatching { server.close() }
        done(answer)
    }

    override fun close() {
        over.set(true)
        runCatching { server.close() }
    }

    companion object {
        const val PAGE = "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" " +
            "content=\"width=device-width,initial-scale=1\"><title>Claktory</title>" +
            "<p style=\"font:18px sans-serif;text-align:center;margin-top:40vh\">You can go back to Claktory.</p>"

        private const val MAX_HEAD = 16 * 1024

        /**
         * The path and query of an HTTP GET's request line; null for
         * anything else. The headers are read through (and dropped), so the
         * browser gets the answer rather than a reset connection.
         */
        fun requestTarget(input: InputStream): String? {
            val head = ByteArrayOutputStream()
            var ended = false
            while (head.size() < MAX_HEAD) {
                val byte = input.read()
                if (byte < 0) break
                head.write(byte)
                val bytes = head.toByteArray()
                if (bytes.size >= 4 && bytes[bytes.size - 4] == '\r'.code.toByte() &&
                    bytes[bytes.size - 3] == '\n'.code.toByte() && bytes[bytes.size - 2] == '\r'.code.toByte() &&
                    bytes[bytes.size - 1] == '\n'.code.toByte()
                ) {
                    ended = true
                    break
                }
            }
            if (!ended) return null
            val line = head.toString("ISO-8859-1").substringBefore("\r\n").split(' ')
            if (line.size != 3 || line[0] != "GET" || !line[2].startsWith("HTTP/1.")) return null
            return line[1].takeIf { it.startsWith("/") }
        }

        private fun respond(output: OutputStream, status: String, body: String) {
            val bytes = body.toByteArray()
            val head = "HTTP/1.1 $status\r\n" +
                (if (bytes.isEmpty()) "" else "Content-Type: text/html; charset=utf-8\r\n") +
                "Content-Length: ${bytes.size}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n" +
                "Connection: close\r\n\r\n"
            output.write(head.toByteArray(Charsets.ISO_8859_1))
            output.write(bytes)
            output.flush()
        }
    }
}

/**
 * Sign in with Google for an organization (app/lib/org/google_sign_in.dart),
 * on Android: Google's own page in a Custom Tab, never a web view of the
 * app's, with PKCE; the code comes back to a [GoogleLoopback], is exchanged
 * here, and only Google's ID token goes back.
 *
 * factory/google: "idToken" ({clientId, clientSecret?, authorize, token,
 * nonce, loginHint?}) → the ID token. Fails with "cancelled" when the person
 * closes the page or declines on Google's, "busy" while another sign-in is
 * open, and "failed" with what went wrong otherwise. "cancel" closes the
 * page open now, its "idToken" answered "cancelled". A release build only
 * ever goes to Google's own pages.
 */
class GoogleSignIn(messenger: BinaryMessenger, private val activity: Activity) : HostLifecycle, AutoCloseable {
    private val channel = MethodChannel(messenger, "factory/google")
    private val main = Handler(Looper.getMainLooper())

    private enum class Phase { WAITING, EXCHANGING }

    /** The sign-in open now: one at a time, touched only on the main thread. */
    private class Open(
        val request: GoogleAuthRequest,
        val loopback: GoogleLoopback,
        val result: MethodChannel.Result,
    ) {
        var phase = Phase.WAITING

        /** Google's page was opened and the app left the screen for it. */
        var shown = false
    }

    private var open: Open? = null

    init {
        channel.setMethodCallHandler { call, result -> onMethodCall(call, result) }
    }

    fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "idToken" -> start(call.arguments as? Map<*, *> ?: emptyMap<Any, Any>(), result)
            "cancel" -> {
                // The app's own Cancel: the page closes, and the sign-in is cancelled.
                val wasShown = open?.shown == true
                answer { it.error("cancelled", null, null) }
                if (wasShown) toApp()
                result.success(null)
            }
            else -> result.notImplemented()
        }
    }

    private fun start(args: Map<*, *>, result: MethodChannel.Result) {
        if (open != null) return result.error("busy", "Another sign-in is open.", null)
        val loopback = try {
            GoogleLoopback()
        } catch (_: IOException) {
            return result.error("failed", "Google's sign-in couldn't open.", null)
        }
        val request = GoogleAuthRequest.make(
            clientId = args["clientId"] as? String,
            authorize = args["authorize"] as? String,
            token = args["token"] as? String,
            nonce = args["nonce"] as? String,
            loginHint = args["loginHint"] as? String,
            port = loopback.port,
            clientSecret = args["clientSecret"] as? String,
        )
        if (request == null) {
            loopback.close()
            return result.error("failed", "This sign-in isn't set up right.", null)
        }
        val now = Open(request, loopback, result)
        open = now
        loopback.start(check = request::answer) { answer -> main.post { answered(now, answer) } }
        val page = Intent(Intent.ACTION_VIEW, Uri.parse(request.url))
            .addCategory(Intent.CATEGORY_BROWSABLE)
            // A Custom Tab, without the library: a browser that has them shows one.
            .putExtras(Bundle().apply { putBinder(WebAuth.EXTRA_SESSION, null) })
        try {
            activity.startActivity(page)
        } catch (_: ActivityNotFoundException) {
            answer { it.error("failed", "Google's sign-in couldn't open.", null) }
        }
    }

    private fun answered(sign: Open, answer: GoogleAuthRequest.Answer) {
        if (open !== sign) return
        when (answer) {
            is GoogleAuthRequest.Answer.Code -> {
                sign.phase = Phase.EXCHANGING
                exchange(sign, answer.code)
            }
            GoogleAuthRequest.Answer.Declined -> answer { it.error("cancelled", null, null) }
            is GoogleAuthRequest.Answer.Failed -> answer { it.error("failed", answer.message, null) }
            GoogleAuthRequest.Answer.Stray -> return
        }
        if (sign.shown) toApp()
    }

    private fun exchange(sign: Open, code: String) {
        Thread({
            val outcome = runCatching { post(sign.request.token, sign.request.exchange(code)) }
                .fold(
                    onSuccess = { (status, body) -> GoogleAuthRequest.idToken(status, body) },
                    onFailure = { Result.failure(GoogleSignInFailure("Couldn't reach Google's sign-in. Check your connection and try again.")) },
                )
            main.post {
                if (open !== sign) return@post
                outcome.fold(
                    onSuccess = { token -> answer { it.success(token) } },
                    onFailure = { failure -> answer { it.error("failed", failure.message, null) } },
                )
            }
        }, "google-sign-in-exchange").start()
    }

    /** POSTs [form] to [address]: no cache, no redirects followed; the status and up to 64 KiB of the answer. */
    private fun post(address: String, form: String): Pair<Int, String> {
        val connection = URL(address).openConnection() as HttpURLConnection
        try {
            connection.requestMethod = "POST"
            connection.doOutput = true
            connection.useCaches = false
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 30_000
            connection.readTimeout = 30_000
            connection.setRequestProperty("Content-Type", "application/x-www-form-urlencoded")
            connection.setRequestProperty("Accept", "application/json")
            connection.outputStream.use { it.write(form.toByteArray()) }
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream
            val body = stream?.use { input ->
                val out = ByteArrayOutputStream()
                val buffer = ByteArray(8192)
                while (out.size() < 64 * 1024) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    out.write(buffer, 0, read)
                }
                out.toString("UTF-8")
            }.orEmpty()
            return status to body
        } finally {
            connection.disconnect()
        }
    }

    /** Answers the sign-in open now, once, and closes its listener. */
    private fun answer(reply: (MethodChannel.Result) -> Unit) {
        val sign = open ?: return
        open = null
        sign.loopback.close()
        reply(sign.result)
    }

    private fun toApp() = activity.startActivity(WebAuth.backToApp(activity))

    override fun onPause() {
        open?.let { if (it.phase == Phase.WAITING) it.shown = true }
    }

    override fun onResume() {
        // Back in the app while Google's page still waited: the person closed it.
        val sign = open ?: return
        if (sign.phase == Phase.WAITING && sign.shown) answer { it.error("cancelled", null, null) }
    }

    override fun close() {
        // Not cancel(): bringing the app back while it closes would open it again.
        answer { it.error("cancelled", null, null) }
        channel.setMethodCallHandler(null)
    }
}

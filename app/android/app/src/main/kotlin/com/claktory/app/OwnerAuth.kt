package com.claktory.app

import android.annotation.SuppressLint
import android.app.Activity
import android.app.KeyguardManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import io.flutter.plugin.common.MethodChannel

/**
 * factory/device's authenticateOwner {reason}, as the iPhone's and the
 * Mac's: the phone's owner confirms it's them, with a strong biometric
 * (fingerprint, face) or the screen lock's PIN, pattern or password, before
 * the app signs an approval (app/lib/device_approval.dart). Answers "ok",
 * "cancelled", "failed" or "unavailable" (no screen lock to ask for); an
 * empty reason fails without asking. Each call is a prompt of its own:
 * nothing confirmed earlier counts. A second call while one is open
 * answers "cancelled".
 *
 * Android 11 and later: BiometricPrompt with BIOMETRIC_STRONG or
 * DEVICE_CREDENTIAL. Android 10: BiometricPrompt with the screen lock
 * allowed. Before 10: the screen lock's own confirmation, which takes
 * biometrics only where the phone's maker offers them there.
 */
class OwnerAuth(private val activity: Activity) : HostLifecycle, AutoCloseable {
    private var result: MethodChannel.Result? = null
    private var cancel: CancellationSignal? = null

    fun authenticate(arguments: Any?, result: MethodChannel.Result) {
        val reason = ((arguments as? Map<*, *>)?.get("reason") as? String).orEmpty()
        if (reason.isEmpty()) return result.success(OwnerAnswers.FAILED)
        if (this.result != null) return result.success(OwnerAnswers.CANCELLED)
        if (activity.isFinishing) return result.success(OwnerAnswers.CANCELLED)
        val keyguard = activity.getSystemService(KeyguardManager::class.java)
        if (keyguard == null || !keyguard.isDeviceSecure) return result.success(OwnerAnswers.UNAVAILABLE)
        this.result = result
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) prompt(reason) else confirmCredential(keyguard, reason)
    }

    @SuppressLint("NewApi")
    private fun prompt(reason: String) {
        val builder = BiometricPrompt.Builder(activity).setTitle(reason)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            builder.setAllowedAuthenticators(
                BiometricManager.Authenticators.BIOMETRIC_STRONG or BiometricManager.Authenticators.DEVICE_CREDENTIAL,
            )
        } else {
            @Suppress("DEPRECATION")
            builder.setDeviceCredentialAllowed(true)
        }
        val signal = CancellationSignal()
        cancel = signal
        try {
            builder.build().authenticate(
                signal,
                activity.mainExecutor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) =
                        answer(OwnerAnswers.OK)

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) =
                        answer(OwnerAnswers.forError(errorCode))
                },
            )
        } catch (error: RuntimeException) {
            answer(OwnerAnswers.FAILED)
        }
    }

    private fun confirmCredential(keyguard: KeyguardManager, reason: String) {
        @Suppress("DEPRECATION")
        val intent = keyguard.createConfirmDeviceCredentialIntent(reason, null)
            ?: return answer(OwnerAnswers.UNAVAILABLE)
        try {
            @Suppress("DEPRECATION")
            activity.startActivityForResult(intent, REQUEST)
        } catch (error: ActivityNotFoundException) {
            answer(OwnerAnswers.FAILED)
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != REQUEST) return false
        answer(if (resultCode == Activity.RESULT_OK) OwnerAnswers.OK else OwnerAnswers.CANCELLED)
        return true
    }

    private fun answer(answer: String) {
        val pending = result ?: return
        result = null
        cancel = null
        pending.success(answer)
    }

    override fun close() {
        cancel?.cancel()
        answer(OwnerAnswers.CANCELLED)
    }

    companion object {
        /** Ours alone among the activity's requests (MainActivity forwards every result). */
        const val REQUEST = 0x417A
    }
}

/** What authenticateOwner answers: pure, so it's tested on the JVM. */
object OwnerAnswers {
    const val OK = "ok"
    const val CANCELLED = "cancelled"
    const val FAILED = "failed"
    const val UNAVAILABLE = "unavailable"

    /**
     * A prompt that ended without the owner: the person (or the system)
     * closing it is cancelled, as on the iPhone; a phone with nothing to
     * ask for is unavailable; anything else (too many tries, a sensor
     * that isn't working) failed.
     */
    fun forError(code: Int): String = when (code) {
        BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED,
        BiometricPrompt.BIOMETRIC_ERROR_CANCELED,
        -> CANCELLED
        BiometricPrompt.BIOMETRIC_ERROR_NO_DEVICE_CREDENTIAL -> UNAVAILABLE
        else -> FAILED
    }
}

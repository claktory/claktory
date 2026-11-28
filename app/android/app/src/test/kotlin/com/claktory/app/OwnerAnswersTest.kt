package com.claktory.app

import android.annotation.SuppressLint
import android.hardware.biometrics.BiometricPrompt
import org.junit.Assert.assertEquals
import org.junit.Test

@SuppressLint("InlinedApi") // constants, inlined at compile time
class OwnerAnswersTest {
    @Test
    fun closingThePromptIsCancelledAndNothingSaysSo() {
        for (code in listOf(
            BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED,
            BiometricPrompt.BIOMETRIC_ERROR_CANCELED,
        )) {
            assertEquals("$code", OwnerAnswers.CANCELLED, OwnerAnswers.forError(code))
        }
    }

    @Test
    fun onlyAPhoneWithNoScreenLockIsUnavailable() {
        assertEquals(OwnerAnswers.UNAVAILABLE, OwnerAnswers.forError(BiometricPrompt.BIOMETRIC_ERROR_NO_DEVICE_CREDENTIAL))
    }

    @Test
    fun tooManyTriesOrABrokenSensorFailRatherThanPassAsCancelled() {
        for (code in listOf(
            BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT,
            BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT_PERMANENT,
            BiometricPrompt.BIOMETRIC_ERROR_TIMEOUT,
            BiometricPrompt.BIOMETRIC_ERROR_HW_UNAVAILABLE,
            BiometricPrompt.BIOMETRIC_ERROR_HW_NOT_PRESENT,
            BiometricPrompt.BIOMETRIC_ERROR_NO_BIOMETRICS,
            BiometricPrompt.BIOMETRIC_ERROR_UNABLE_TO_PROCESS,
            BiometricPrompt.BIOMETRIC_ERROR_VENDOR,
            999,
        )) {
            assertEquals("$code", OwnerAnswers.FAILED, OwnerAnswers.forError(code))
        }
    }
}

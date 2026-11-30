package com.claktory.app

import org.junit.Assert.assertEquals
import org.junit.Test

class SendKeepPolicyTest {
    private val sdk = SendKeepPolicy.FIRST_SDK

    private fun pending(
        count: Int,
        sdk: Int = this.sdk,
        running: Boolean = false,
        visible: Boolean = true,
        spent: Boolean = false,
    ) = SendKeepPolicy.pending(count, sdk, running, visible, spent)

    @Test
    fun aSendStartedWhileTheAppShowsKeepsItInTheForegroundUntilTheSendsAreDone() {
        assertEquals(SendKeep.START, pending(1))
        assertEquals(SendKeep.NOTHING, pending(2, running = true))
        assertEquals(SendKeep.NOTHING, pending(1, running = true, visible = false))
        assertEquals(SendKeep.STOP, pending(0, running = true, visible = false))
        assertEquals(SendKeep.NOTHING, pending(0))
    }

    @Test
    fun aSendThatStartsAfterThePersonLeftIsNotKept() {
        assertEquals(SendKeep.NOTHING, pending(1, visible = false))
    }

    @Test
    fun onceAndroidEndedItNoneStartsUntilTheSendsInFlightAreDone() {
        assertEquals(SendKeep.NOTHING, pending(1, spent = true))
        assertEquals(SendKeep.NOTHING, pending(3, spent = true))
    }

    @Test
    fun beforeAndroid14NothingChanges() {
        assertEquals(SendKeep.NOTHING, pending(1, sdk = sdk - 1))
        assertEquals(SendKeep.NOTHING, pending(0, sdk = sdk - 1, running = true))
    }
}

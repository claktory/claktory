package com.claktory.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class AudioCoreTest {
    private class FakeSound(
        val path: String,
        val kind: AudioKind,
        val onEnd: () -> Unit,
        private val failPlay: Boolean = false,
    ) : Sound {
        override val durationMs = 5_000
        override var positionMs = 0
        override var playing = false
        var released = false
        var speed = 1f

        override fun play(rate: Float) {
            if (failPlay) throw IllegalStateException("can't")
            playing = true
            this.speed = rate
        }

        override fun setRate(rate: Float) {
            check(playing) { "a paused MediaPlayer given a speed starts playing" }
            this.speed = rate
        }

        override fun pause() {
            playing = false
        }

        override fun seekTo(ms: Int) {
            positionMs = ms
        }

        override fun release() {
            released = true
            playing = false
        }
    }

    private class FakeTicker : Ticker {
        var tick: (() -> Unit)? = null
        var every = 0L

        override fun start(every: Long, tick: () -> Unit) {
            this.every = every
            this.tick = tick
        }

        override fun stop() {
            tick = null
        }
    }

    private val sounds = mutableListOf<FakeSound>()
    private val events = mutableListOf<Map<String, Any>>()
    private val active = mutableListOf<Boolean>()
    private val focus = mutableListOf<AudioKind?>()
    private val shown = mutableListOf<NowPlaying?>()
    private val ticker = FakeTicker()
    private var refuse = emptySet<String>()
    private var failPlay = false

    private val core = AudioCore(
        open = { path, kind, onEnd ->
            if (path in refuse) throw java.io.IOException("unreadable")
            FakeSound(path, kind, onEnd, failPlay).also { sounds += it }
        },
        ticker = ticker,
        emit = { events += it },
        active = {
            focus += it
            if (active.lastOrNull() != (it != null)) active += it != null
        },
        nowPlaying = { shown += it },
    )

    private fun playFile(path: String = "/song.mp3", fromMs: Int = 0) =
        core.play(path, fromMs, AudioKind.FILE, "Song", "Files · Mac")

    private fun states() = events.map { "${it["path"]} ${it["state"]} ${it["positionMs"]}" }

    @Test
    fun playStartsFromWhereAskedAndTicksEvery100ms() {
        core.play("/a.m4a", 1_200)
        assertEquals(1, sounds.size)
        assertTrue(sounds[0].playing)
        assertEquals(listOf("/a.m4a playing 1200"), states())
        assertEquals(5_000, events[0]["durationMs"])
        assertEquals(100L, ticker.every)
        assertEquals(listOf(true), active)
        sounds[0].positionMs = 1_300
        ticker.tick!!()
        assertEquals("/a.m4a playing 1300", states().last())
    }

    @Test
    fun pauseThenPlayResumesTheSameFileFromFromMs() {
        core.play("/a.m4a", 0)
        sounds[0].positionMs = 2_000
        core.pause()
        assertFalse(sounds[0].playing)
        assertEquals(null, ticker.tick)
        assertEquals("/a.m4a paused 2000", states().last())
        core.play("/a.m4a", 2_000)
        assertEquals("the same file isn't opened again", 1, sounds.size)
        assertTrue(sounds[0].playing)
        assertEquals("/a.m4a playing 2000", states().last())
    }

    @Test
    fun anotherFileStopsWhatPlayedFirst() {
        core.play("/a.m4a", 0)
        core.play("/b.m4a", 0)
        assertTrue(sounds[0].released)
        assertEquals(listOf("/a.m4a playing 0", "/a.m4a stopped 0", "/b.m4a playing 0"), states())
        assertEquals(listOf(true, false, true), active)
    }

    @Test
    fun theEndSaysEndedAtItsLengthAndLetsGo() {
        core.play("/a.m4a", 0)
        sounds[0].onEnd()
        assertEquals("/a.m4a ended 5000", states().last())
        assertTrue(sounds[0].released)
        assertEquals(null, ticker.tick)
        assertEquals(listOf(true, false), active)
        // A stale end, from a sound already stopped, says nothing.
        val before = events.size
        sounds[0].onEnd()
        assertEquals(before, events.size)
    }

    @Test
    fun seekMovesWithinTheRecordingAndSaysWhereItIs() {
        core.play("/a.m4a", 0)
        core.seek(9_000)
        assertEquals("/a.m4a playing 5000", states().last())
        core.pause()
        core.seek(-5)
        assertEquals("/a.m4a paused 0", states().last())
    }

    @Test
    fun stopSaysStoppedOnceAndNothingAfter() {
        core.play("/a.m4a", 0)
        core.stop()
        assertEquals("/a.m4a stopped 0", states().last())
        val before = events.size
        core.stop()
        core.pause()
        core.seek(10)
        assertEquals(before, events.size)
        assertEquals(listOf(true, false), active)
    }

    @Test
    fun anInterruptionPausesOnlyWhatPlays() {
        core.play("/a.m4a", 0)
        core.interrupt()
        assertFalse(sounds[0].playing)
        assertEquals("/a.m4a paused 0", states().last())
        val before = events.size
        core.interrupt()
        assertEquals(before, events.size)
    }

    @Test
    fun aFileThatCantBePlayedIsRefused() {
        refuse = setOf("/bad.m4a")
        try {
            core.play("/bad.m4a", 0)
            fail("played")
        } catch (refused: AudioCore.Refused) {
            assertEquals("This recording can't be played.", refused.message)
        }
        failPlay = true
        try {
            core.play("/a.m4a", 0)
            fail("played")
        } catch (refused: AudioCore.Refused) {
            assertEquals("This recording can't be played.", refused.message)
        }
        failPlay = false
        refuse = setOf("/bad.mp3")
        try {
            playFile("/bad.mp3")
            fail("played")
        } catch (refused: AudioCore.Refused) {
            assertEquals("This file can't be played.", refused.message)
        }
    }

    @Test
    fun aFileBeforeKindsWereSentIsAVoiceMessage() {
        assertEquals(AudioKind.VOICE, AudioKind.of(null))
        assertEquals(AudioKind.VOICE, AudioKind.of("voice"))
        assertEquals(AudioKind.FILE, AudioKind.of("file"))
    }

    @Test
    fun rateIsKeptWithinHalfToTwiceAndSaidInEveryEvent() {
        playFile()
        assertEquals(1.0, events.last()["rate"])
        core.rate(1.5f)
        assertEquals(1.5f, sounds[0].speed)
        assertEquals(1.5, events.last()["rate"])
        assertEquals("playing", events.last()["state"])
        core.rate(4f)
        assertEquals(2f, sounds[0].speed)
        core.rate(0.1f)
        assertEquals(0.5f, sounds[0].speed)
        sounds[0].positionMs = 1_000
        ticker.tick!!()
        assertEquals(0.5, events.last()["rate"])
    }

    @Test
    fun aRateChosenWhilePausedAppliesWhenItPlaysOn() {
        playFile()
        core.pause()
        core.rate(1.25f)
        assertEquals("not given to the paused player", 1f, sounds[0].speed)
        assertFalse(sounds[0].playing)
        assertEquals("paused", events.last()["state"])
        assertEquals(1.25, events.last()["rate"])
        playFile()
        assertEquals(1.25f, sounds[0].speed)
    }

    @Test
    fun aNewFileStartsAtTheUsualSpeed() {
        playFile("/a.mp3")
        core.rate(2f)
        playFile("/b.mp3")
        assertEquals(1f, sounds[1].speed)
        assertEquals(listOf("/a.mp3 stopped", "/b.mp3 playing"), events.takeLast(2).map { "${it["path"]} ${it["state"]}" })
        assertEquals(1.0, events.last()["rate"])
    }

    @Test
    fun prepareSaysHowLongWithoutTouchingWhatPlays() {
        val core = AudioCore(
            open = { path, kind, onEnd -> FakeSound(path, kind, onEnd).also { sounds += it } },
            ticker = ticker,
            emit = { events += it },
            probe = { path -> if (path == "/other.mp3") 61_000 else throw java.io.IOException("unreadable") },
        )
        core.play("/a.m4a", 0)
        val before = events.size
        assertEquals(61_000, core.prepare("/other.mp3"))
        assertEquals("the one playing, by its own player", 5_000, core.prepare("/a.m4a"))
        assertEquals(before, events.size)
        assertEquals(1, sounds.size)
        assertTrue(sounds[0].playing)
        try {
            core.prepare("/notes.txt")
            fail("prepared")
        } catch (refused: AudioCore.Refused) {
            assertEquals("This file can't be played.", refused.message)
        }
        assertTrue(sounds[0].playing)
    }

    @Test
    fun prepareOnItsOwnOpensTheFileAndLetsItGo() {
        assertEquals(5_000, core.prepare("/song.mp3"))
        assertEquals(AudioKind.FILE, sounds.single().kind)
        assertTrue(sounds.single().released)
        assertTrue(events.isEmpty())
        assertTrue(focus.isEmpty())
    }

    @Test
    fun aSoundFileIsShownInTheMediaControlsAsItChanges() {
        playFile(fromMs = 1_000)
        assertEquals(NowPlaying("Song", "Files · Mac", 5_000, 1_000, playing = true, rate = 1f), shown.last())
        val count = shown.size
        sounds[0].positionMs = 1_100
        ticker.tick!!()
        assertEquals("ticks aren't shown; the controls run their own clock", count, shown.size)
        core.pause()
        assertEquals(false, shown.last()!!.playing)
        assertEquals(1_100, shown.last()!!.positionMs)
        core.seek(3_000)
        assertEquals(3_000, shown.last()!!.positionMs)
        core.rate(1.5f)
        assertEquals(1.5f, shown.last()!!.rate)
        core.stop()
        assertEquals(null, shown.last())
    }

    @Test
    fun aVoiceMessageIsntShownInTheMediaControls() {
        core.play("/a.m4a", 0)
        core.pause()
        assertTrue(shown.all { it == null })
        playFile()
        sounds[1].onEnd()
        assertEquals("gone once it ends", null, shown.last())
    }

    @Test
    fun theMediaControlsMoveFifteenSecondsWithinTheFile() {
        playFile(fromMs = 1_000)
        core.skip(-AudioCore.SKIP_MS)
        assertEquals(0, sounds[0].positionMs)
        core.skip(AudioCore.SKIP_MS)
        assertEquals(5_000, sounds[0].positionMs)
        assertEquals("/song.mp3 playing 5000", states().last())
    }

    @Test
    fun theMediaControlsPlayOnFromWhereItPaused() {
        playFile()
        sounds[0].positionMs = 2_500
        core.pause()
        assertTrue(core.resume())
        assertTrue(sounds[0].playing)
        assertEquals("/song.mp3 playing 2500", states().last())
        assertEquals(true, shown.last()!!.playing)
        assertEquals(1, sounds.size)
        core.stop()
        assertFalse("nothing to play on", core.resume())
    }

    @Test
    fun aSoundFilePlaysOnByItselfAfterACall() {
        playFile()
        core.focusLost()
        assertFalse(sounds[0].playing)
        assertEquals("paused", events.last()["state"])
        core.focusBack()
        assertTrue(sounds[0].playing)
        assertEquals("playing", events.last()["state"])
    }

    @Test
    fun aVoiceMessageStaysPausedAfterACall() {
        core.play("/a.m4a", 0)
        core.focusLost()
        core.focusBack()
        assertFalse(sounds[0].playing)
        assertEquals("paused", events.last()["state"])
    }

    @Test
    fun pausedByThePersonDuringACallItStaysPaused() {
        playFile()
        core.focusLost()
        core.pause()
        core.focusBack()
        assertFalse(sounds[0].playing)
    }

    @Test
    fun anotherAppTakingTheSpeakerForGoodDoesntPlayOnAfter() {
        playFile()
        core.focusLost()
        core.interrupt()
        core.focusBack()
        assertFalse(sounds[0].playing)
    }

    @Test
    fun leavingTheScreenPausesAVoiceMessageButNotASoundFile() {
        playFile()
        core.leftScreen()
        assertTrue(sounds[0].playing)
        core.play("/a.m4a", 0)
        core.leftScreen()
        assertFalse(sounds[1].playing)
        assertEquals("/a.m4a paused 0", states().last())
    }

    @Test
    fun theSpeakerIsAskedForAsWhatPlaysNeedsIt() {
        playFile()
        core.play("/a.m4a", 0)
        core.stop()
        assertEquals(listOf(AudioKind.FILE, null, AudioKind.VOICE, null), focus)
    }
}

class FrameTest {
    @Test
    fun aTextureThatDoesntTurnLeavesTheTurnToTheApp() {
        assertEquals(Frame(1920, 1080, 1), Frame.of(1920, 1080, 90, turned = false))
        assertEquals(Frame(1920, 1080, 3), Frame.of(1920, 1080, 270, turned = false))
        assertEquals(Frame(1920, 1080, 3), Frame.of(1920, 1080, -90, turned = false))
        assertEquals(Frame(640, 480, 0), Frame.of(640, 480, 0, turned = false))
    }

    @Test
    fun aTextureThatTurnsGivesTheTurnedSize() {
        assertEquals(Frame(1080, 1920, 0), Frame.of(1920, 1080, 90, turned = true))
        assertEquals(Frame(1920, 1080, 0), Frame.of(1920, 1080, 180, turned = true))
    }
}

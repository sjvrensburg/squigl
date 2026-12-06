package io.github.sjvrensburg.squigl

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SenderTest {
    /** A computer that takes nothing until it is let. */
    private class Gate : OutputStream() {
        val open = CountDownLatch(1)
        val entered = CountDownLatch(1)
        val taken = ByteArrayOutputStream()
        override fun write(b: Int) = throw UnsupportedOperationException()
        override fun write(b: ByteArray) {
            entered.countDown()
            open.await()
            synchronized(taken) { taken.write(b) }
        }
        fun bytes(): List<Byte> = synchronized(taken) { taken.toByteArray().toList() }
    }

    private fun waitFor(what: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000
        while (!what()) {
            assertTrue("timed out", System.nanoTime() < until)
            Thread.sleep(2)
        }
    }

    @Test
    fun everythingArrivesInOrder() {
        val gate = Gate().apply { open.countDown() }
        val sender = Sender(gate) { throw it }
        sender.control(byteArrayOf(1))
        assertTrue(sender.video(byteArrayOf(2, 2), key = true))
        sender.control(byteArrayOf(3))
        waitFor { gate.bytes().size == 4 }
        assertEquals(listOf<Byte>(1, 2, 2, 3), gate.bytes())
        sender.close()
    }

    @Test
    fun aComputerThatTakesNothingCostsVideoUntilAKeyFrame() {
        val gate = Gate()
        val sender = Sender(gate, limit = 10) { throw it }
        // The first is being written (and blocked); the next two fill the queue.
        assertTrue(sender.video(ByteArray(6) { 1 }, key = true))
        assertTrue(gate.entered.await(5, TimeUnit.SECONDS))
        assertTrue(sender.video(ByteArray(6) { 2 }, key = false))
        assertFalse(sender.video(ByteArray(6) { 3 }, key = false))
        // Controls are never dropped, and a frame that needs the dropped one is.
        sender.control(byteArrayOf(9))
        waitFor { sender.stalledMs() > 0 }
        gate.open.countDown()
        waitFor { gate.bytes().size == 13 }
        assertFalse(sender.video(ByteArray(6) { 4 }, key = false))
        assertTrue(sender.video(ByteArray(6) { 5 }, key = true))
        assertTrue(sender.video(ByteArray(2) { 6 }, key = false))
        waitFor { gate.bytes().size == 21 }
        assertEquals(
            List(6) { 1.toByte() } + List(6) { 2.toByte() } + listOf<Byte>(9) + List(6) { 5.toByte() } + List(2) { 6.toByte() },
            gate.bytes(),
        )
        assertEquals(0, sender.stalledMs())
        sender.close()
    }

    @Test
    fun aStoppedStreamsVideoIsForgottenAndControlsKept() {
        val gate = Gate()
        val sender = Sender(gate) { throw it }
        sender.control(byteArrayOf(1))
        assertTrue(gate.entered.await(5, TimeUnit.SECONDS))
        assertTrue(sender.video(byteArrayOf(2), key = true))
        sender.control(byteArrayOf(3))
        sender.dropVideo()
        gate.open.countDown()
        waitFor { gate.bytes().size == 2 }
        assertEquals(listOf<Byte>(1, 3), gate.bytes())
        sender.close()
    }

    @Test
    fun aLinkThatIsGoneIsReportedOnce() {
        val failures = CountDownLatch(1)
        val broken = object : OutputStream() {
            override fun write(b: Int) = throw IOException("gone")
            override fun write(b: ByteArray) = throw IOException("gone")
        }
        val sender = Sender(broken) { failures.countDown() }
        sender.control(byteArrayOf(1))
        assertTrue(failures.await(5, TimeUnit.SECONDS))
        assertFalse(sender.video(byteArrayOf(2), key = true))
    }
}

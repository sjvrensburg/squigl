package io.github.sjvrensburg.squigl

import java.io.File
import java.nio.ByteBuffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The app against squigl-core's own encodings: `messages.txt` is written by
 * wire.rs's tests (`every_message`), one message a line as hex, in this order.
 */
class WireTest {
    private val recorded: List<ByteArray> =
        File(System.getProperty("squigl.messages")!!).readLines().filter { it.isNotBlank() }.map { line ->
            ByteArray(line.length / 2) { line.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
        }

    private fun parse(bytes: ByteArray): FromHost {
        val r = Reassembler()
        r.feed(bytes, bytes.size)
        return r.next()!!.also { assertNull(r.next()) }
    }

    @Test
    fun whatThePhoneSendsIsByteForByteWhatSquiglWrites() {
        assertEquals(14, recorded.size)
        val camera = CameraInfo("0", Lens.BACK, listOf(1920 to 1080, 1280 to 720), 1.0f to 8.0f, true)
        assertArrayEquals(recorded[0], Wire.hello("0.1.0", "samsung SM-A307FN", 33, listOf(camera)))
        assertArrayEquals(recorded[2], Wire.started(1920, 1080))
        assertArrayEquals(recorded[5], Wire.reset("0123456789abcdef".toByteArray()))
        val key = byteArrayOf(0, 0, 0, 1, 0x65, 9, 9)
        assertArrayEquals(recorded[6], Wire.video(123_456_789, Wire.FLAG_KEY_FRAME, ByteBuffer.wrap(key)))
        val config = byteArrayOf(0, 0, 0, 1, 0x67)
        assertArrayEquals(recorded[7], Wire.video(0, Wire.FLAG_CONFIG, ByteBuffer.wrap(config)))
        assertArrayEquals(recorded[10], Wire.cameraState(2.5f, false))
        assertArrayEquals(recorded[12], Wire.pong(7))
        assertArrayEquals(recorded[13], Wire.failure("camera-in-use", "another app has the camera"))
    }

    @Test
    fun whatSquiglSendsIsRead() {
        assertEquals(FromHost.Begin(Start("0", 1920, 1080, 30, 8_000_000)), parse(recorded[1]))
        assertEquals(FromHost.Stop, parse(recorded[3]))
        assertEquals(FromHost.KeyFrame, parse(recorded[4]))
        val reset = parse(recorded[5]) as FromHost.Reset
        assertArrayEquals("0123456789abcdef".toByteArray(), reset.token)
        assertEquals(FromHost.SetZoom(2.5f), parse(recorded[8]))
        assertEquals(FromHost.SetTorch(true), parse(recorded[9]))
        assertEquals(FromHost.Ping(7), parse(recorded[11]))
    }

    @Test
    fun aCameraWithoutZoomSaysNull() {
        val hello = String(Wire.hello("1", "d", 30, listOf(CameraInfo("1", Lens.FRONT, listOf(640 to 480), null, false))))
        assertTrue(hello, hello.endsWith("{\"id\":\"1\",\"lens\":\"front\",\"sizes\":[[640,480]],\"zoom\":null,\"torch\":false}]}"))
        assertTrue(String(Wire.cameraState(null, null)).endsWith("{\"zoom\":null,\"torch\":null}"))
    }

    @Test
    fun textIsEscaped() {
        val failure = String(Wire.failure("error", "a \"quoted\" back\\slash\nline"))
        assertTrue(failure, failure.endsWith("\"message\":\"a \\\"quoted\\\" back\\\\slash\\u000aline\"}"))
    }

    @Test
    fun messagesComeOutOfAnyPieces() {
        val all = recorded[1] + recorded[3] + recorded[8] + recorded[11]
        for (piece in listOf(1, 3, 64, all.size)) {
            val r = Reassembler()
            val seen = mutableListOf<FromHost>()
            var at = 0
            while (at < all.size) {
                val n = minOf(piece, all.size - at)
                r.feed(all.copyOfRange(at, at + n), n)
                at += n
                while (true) seen.add(r.next() ?: break)
            }
            assertEquals(
                listOf(FromHost.Begin(Start("0", 1920, 1080, 30, 8_000_000)), FromHost.Stop,
                    FromHost.SetZoom(2.5f), FromHost.Ping(7)),
                seen,
            )
        }
    }

    @Test
    fun aKindFromTheFutureIsSkipped() {
        val r = Reassembler()
        val bytes = byteArrayOf(0x55, 3, 0, 0, 0, 1, 2, 3) + recorded[3]
        r.feed(bytes, bytes.size)
        assertEquals(FromHost.Unknown(0x55), r.next())
        assertEquals(FromHost.Stop, r.next())
        assertNull(r.next())
    }

    @Test
    fun nonsenseIsAnErrorNotAWait() {
        val tooLong = Reassembler()
        tooLong.feed(byteArrayOf(0x02, -1, -1, -1, 0x7f), 5)
        assertThrows(WireException::class.java) { tooLong.next() }
        val notJson = Reassembler()
        notJson.feed(byteArrayOf(0x02, 2, 0, 0, 0, 'n'.code.toByte(), 'o'.code.toByte()), 7)
        assertThrows(WireException::class.java) { notJson.next() }
        val shortZoom = Reassembler()
        shortZoom.feed(byteArrayOf(0x20, 1, 0, 0, 0, 1), 6)
        assertThrows(WireException::class.java) { shortZoom.next() }
    }
}

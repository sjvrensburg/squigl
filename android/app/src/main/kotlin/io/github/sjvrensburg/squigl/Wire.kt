// What squigl and this app say to each other over the accessory link: the Kotlin
// half of squigl-core's accessory/wire.rs, which has the table of messages. Keep
// the two in step; both are tested against the same file of encoded messages
// (crates/squigl-core/testdata/accessory/messages.txt).
//
// Every message is kind u8, length u32 (little-endian), then that many bytes.
// Nothing here touches Android, so the JVM tests cover all of it.
package io.github.sjvrensburg.squigl

import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.json.JSONException
import org.json.JSONObject

/** Which way a camera looks, as the link names it. */
enum class Lens(val wire: String) { BACK("back"), FRONT("front"), EXTERNAL("external") }

/** One camera, as the hello lists it. Sizes are largest first. */
data class CameraInfo(
    val id: String,
    val lens: Lens,
    val sizes: List<Pair<Int, Int>>,
    val zoom: Pair<Float, Float>?,
    val torch: Boolean,
)

/** What the computer asks for. */
data class Start(val camera: String, val width: Int, val height: Int, val fps: Int, val bitrate: Int)

/** A message from the computer. */
sealed interface FromHost {
    data class Begin(val start: Start) : FromHost
    data object Stop : FromHost
    data object KeyFrame : FromHost
    /** Start over: stop, send [token] back, say hello. */
    class Reset(val token: ByteArray) : FromHost
    data class SetZoom(val ratio: Float) : FromHost
    data class SetTorch(val on: Boolean) : FromHost
    data class Ping(val value: Long) : FromHost
    /** A kind this build does not know, skipped. */
    data class Unknown(val kind: Int) : FromHost
}

/** The stream made no sense: the link is out of step and is closed. */
class WireException(message: String) : Exception(message)

object Wire {
    const val PROTOCOL = 1

    /** Longer than any message there is reason to send. */
    const val MAX_LENGTH = 64 shl 20

    private const val HELLO = 0x01
    private const val START = 0x02
    private const val STARTED = 0x03
    private const val STOP = 0x04
    private const val KEY_FRAME = 0x05
    private const val RESET = 0x06
    private const val VIDEO = 0x10
    private const val SET_ZOOM = 0x20
    private const val SET_TORCH = 0x21
    private const val CAMERA_STATE = 0x22
    private const val PING = 0x30
    private const val PONG = 0x31
    private const val FAILURE = 0x7f

    const val FLAG_CONFIG = 1
    const val FLAG_KEY_FRAME = 2

    private fun message(kind: Int, payload: ByteArray): ByteArray =
        ByteBuffer.allocate(5 + payload.size).order(ByteOrder.LITTLE_ENDIAN)
            .put(kind.toByte()).putInt(payload.size).put(payload).array()

    private fun text(kind: Int, json: String) = message(kind, json.toByteArray(Charsets.UTF_8))

    /** A JSON string. Written by hand so the bytes are the same on every JVM. */
    private fun quote(s: String): String = buildString {
        append('"')
        for (c in s) {
            when {
                c == '"' -> append("\\\"")
                c == '\\' -> append("\\\\")
                c < ' ' -> append("\\u%04x".format(c.code))
                else -> append(c)
            }
        }
        append('"')
    }

    fun hello(app: String, device: String, android: Int, cameras: List<CameraInfo>): ByteArray {
        val list = cameras.joinToString(",") { c ->
            val sizes = c.sizes.joinToString(",") { "[${it.first},${it.second}]" }
            val zoom = c.zoom?.let { "[${it.first},${it.second}]" } ?: "null"
            "{\"id\":${quote(c.id)},\"lens\":${quote(c.lens.wire)},\"sizes\":[$sizes]," +
                "\"zoom\":$zoom,\"torch\":${c.torch}}"
        }
        return text(
            HELLO,
            "{\"protocol\":$PROTOCOL,\"app\":${quote(app)},\"device\":${quote(device)}," +
                "\"android\":$android,\"cameras\":[$list]}",
        )
    }

    fun started(width: Int, height: Int) = text(STARTED, "{\"width\":$width,\"height\":$height}")

    /** The running camera's controls; null where it has none. */
    fun cameraState(zoom: Float?, torch: Boolean?) =
        text(CAMERA_STATE, "{\"zoom\":${zoom ?: "null"},\"torch\":${torch ?: "null"}}")

    /** A request refused: [code] is one of wire.rs's, [message] is for the log. */
    fun failure(code: String, message: String) =
        text(FAILURE, "{\"code\":${quote(code)},\"message\":${quote(message)}}")

    fun pong(value: Long) =
        message(PONG, ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(value).array())

    fun reset(token: ByteArray) = message(RESET, token)

    /** One access unit: what [data] holds between its position and limit. */
    fun video(ptsUs: Long, flags: Int, data: ByteBuffer): ByteArray {
        val length = 9 + data.remaining()
        return ByteBuffer.allocate(5 + length).order(ByteOrder.LITTLE_ENDIAN)
            .put(VIDEO.toByte()).putInt(length).putLong(ptsUs).put(flags.toByte()).put(data).array()
    }

    internal fun parse(kind: Int, payload: ByteArray): FromHost {
        fun sized(what: String, n: Int): ByteBuffer {
            if (payload.size != n) throw WireException("$what of ${payload.size} bytes, not $n")
            return ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        }
        return when (kind) {
            START -> try {
                val o = JSONObject(String(payload, Charsets.UTF_8))
                FromHost.Begin(
                    Start(o.getString("camera"), o.getInt("width"), o.getInt("height"),
                        o.getInt("fps"), o.getInt("bitrate")),
                )
            } catch (e: JSONException) {
                throw WireException("start: ${e.message}")
            }
            STOP -> FromHost.Stop
            KEY_FRAME -> FromHost.KeyFrame
            RESET -> { sized("reset", 16); FromHost.Reset(payload) }
            SET_ZOOM -> FromHost.SetZoom(sized("zoom", 4).float)
            SET_TORCH -> FromHost.SetTorch(sized("torch", 1).get() != 0.toByte())
            PING -> FromHost.Ping(sized("ping", 8).long)
            else -> FromHost.Unknown(kind)
        }
    }
}

/**
 * Cuts the byte stream back into messages: [feed] what a read returned, then take
 * [next] until it is null.
 */
class Reassembler {
    private var pending = ByteArray(0)
    private var at = 0

    fun feed(bytes: ByteArray, length: Int) {
        val rest = pending.size - at
        val joined = ByteArray(rest + length)
        System.arraycopy(pending, at, joined, 0, rest)
        System.arraycopy(bytes, 0, joined, rest, length)
        pending = joined
        at = 0
    }

    fun next(): FromHost? {
        val have = pending.size - at
        if (have < 5) return null
        val length = ByteBuffer.wrap(pending, at + 1, 4).order(ByteOrder.LITTLE_ENDIAN).int
        if (length < 0 || length > Wire.MAX_LENGTH) {
            throw WireException("a message of $length bytes: the stream is out of step")
        }
        if (have - 5 < length) return null
        val kind = pending[at].toInt() and 0xff
        val payload = pending.copyOfRange(at + 5, at + 5 + length)
        at += 5 + length
        return Wire.parse(kind, payload)
    }
}

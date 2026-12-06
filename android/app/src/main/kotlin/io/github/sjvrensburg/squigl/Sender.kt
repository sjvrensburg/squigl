package io.github.sjvrensburg.squigl

import java.io.IOException
import java.io.OutputStream
import java.util.ArrayDeque

/**
 * Everything that goes to the computer, in order, written by one thread.
 *
 * A write to the accessory blocks until the computer takes it, and a computer whose
 * squigl has quit takes nothing. So nothing else writes: the encoder hands its
 * frames here and goes on. When more than [limit] bytes of video are waiting, video
 * is dropped until the next key frame (a picture missing its predecessors is no
 * picture), and [video] says so, so that one can be asked for.
 */
class Sender(
    private val out: OutputStream,
    private val limit: Int = 8 shl 20,
    private val failed: (IOException) -> Unit,
) {
    private class Item(val bytes: ByteArray, val video: Boolean)

    private val lock = Object()
    private val queue = ArrayDeque<Item>()
    private var videoBytes = 0
    private var waitingForKey = false
    private var closed = false

    /** When the write now under way began (`System.nanoTime`), or 0. */
    @Volatile private var writingSince = 0L

    private val thread = Thread({ run() }, "squigl-usb-write").apply { isDaemon = true; start() }

    /** A message that must arrive: never dropped. */
    fun control(message: ByteArray) {
        synchronized(lock) {
            queue.add(Item(message, false))
            lock.notifyAll()
        }
    }

    /**
     * A video message. False when it was dropped: ask the encoder for a key frame.
     * [key] is true for one a decoder can start from (a key frame or parameter sets).
     */
    fun video(message: ByteArray, key: Boolean): Boolean {
        synchronized(lock) {
            if (closed || (waitingForKey && !key)) return false
            if (videoBytes > 0 && videoBytes + message.size > limit) {
                waitingForKey = true
                return false
            }
            waitingForKey = false
            videoBytes += message.size
            queue.add(Item(message, true))
            lock.notifyAll()
            return true
        }
    }

    /** Forgets video not yet written: the stream it belonged to has stopped. */
    fun dropVideo() {
        synchronized(lock) {
            queue.removeIf { it.video }
            videoBytes = 0
            waitingForKey = false
        }
    }

    /** How long the computer has been taking nothing, in milliseconds. */
    fun stalledMs(): Long {
        val since = writingSince
        return if (since == 0L) 0 else (System.nanoTime() - since) / 1_000_000
    }

    fun close() {
        synchronized(lock) {
            closed = true
            queue.clear()
            lock.notifyAll()
        }
    }

    private fun run() {
        while (true) {
            val item = synchronized(lock) {
                while (queue.isEmpty() && !closed) lock.wait()
                if (closed) return
                queue.poll()!!.also { if (it.video) videoBytes -= it.bytes.size }
            }
            try {
                writingSince = System.nanoTime()
                // One write per message: the accessory driver sends what it is given.
                out.write(item.bytes)
                writingSince = 0
            } catch (e: IOException) {
                writingSince = 0
                val wasOpen = synchronized(lock) { !closed.also { closed = true } }
                if (wasOpen) failed(e)
                return
            }
        }
    }
}

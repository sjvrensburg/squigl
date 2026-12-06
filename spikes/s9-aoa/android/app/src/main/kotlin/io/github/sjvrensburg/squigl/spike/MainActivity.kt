// Spike S9, the phone side. Throwaway: one activity, no service, no error recovery
// beyond logging. It answers one question -- can the back camera reach a USB host as
// H.264 through an Android Open Accessory link, and how well.
//
// The wire format (both ways): type u8, length u32 LE, payload.
//   phone -> host   'H' hello, UTF-8 text
//                   'V' video: pts u64 LE (microseconds), flags u8 (1 config, 2 key
//                       frame), then one Annex-B access unit
//                   'Q' pong: the ping's 8 bytes back
//   host -> phone   'S' start: width u32, height u32, fps u32, bitrate u32 (all LE)
//                   'P' ping: 8 bytes
package io.github.sjvrensburg.squigl.spike

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.util.Log
import android.util.Range
import android.view.Surface
import android.view.WindowManager
import android.widget.ScrollView
import android.widget.TextView
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread

private const val TAG = "squigl-spike"

class MainActivity : Activity() {
    private lateinit var text: TextView
    private var link: ParcelFileDescriptor? = null
    private var output: FileOutputStream? = null
    private var camera: CameraDevice? = null
    private var encoder: MediaCodec? = null
    private val cameraThread = HandlerThread("camera").apply { start() }
    private val cameraHandler = Handler(cameraThread.looper)

    @Volatile private var framesSent = 0L
    @Volatile private var bytesSent = 0L

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        text = TextView(this).apply { setPadding(32, 96, 32, 32); textSize = 14f }
        setContentView(ScrollView(this).apply { addView(text) })
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), 1)
        }
        connect(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        connect(intent)
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) {
        say(if (results.firstOrNull() == PackageManager.PERMISSION_GRANTED) "camera allowed" else "camera refused")
    }

    private fun say(line: String) {
        Log.i(TAG, line)
        runOnUiThread { text.append(line + "\n") }
    }

    /** Opens the accessory the intent brought, or the one already attached. */
    private fun connect(intent: Intent) {
        if (link != null) {
            say("already connected")
            return
        }
        val usb = getSystemService(UsbManager::class.java)
        val accessory: UsbAccessory? =
            intent.getParcelableExtra(UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java)
                ?: usb.accessoryList?.firstOrNull()
        if (accessory == null) {
            say("no accessory: plug into a computer running the spike's host")
            return
        }
        if (!usb.hasPermission(accessory)) {
            // Opened from the launcher rather than by the attach dialog: no grant.
            say("no permission for ${accessory.model}: replug and choose this app in the dialog")
            return
        }
        val pfd = usb.openAccessory(accessory)
        if (pfd == null) {
            say("openAccessory returned null")
            return
        }
        link = pfd
        output = FileOutputStream(pfd.fileDescriptor)
        say("accessory open: ${accessory.manufacturer} ${accessory.model} ${accessory.version}")
        send('H', "squigl-spike ${Build.MANUFACTURER} ${Build.MODEL} Android ${Build.VERSION.RELEASE}".toByteArray())
        thread(name = "usb-read") { readLoop(FileInputStream(pfd.fileDescriptor)) }
    }

    /** One message to the host; whole, or the link is closed. */
    @Synchronized
    private fun send(type: Char, payload: ByteArray, extra: ByteBuffer? = null) {
        val out = output ?: return
        val extraLength = extra?.remaining() ?: 0
        val message = ByteBuffer.allocate(5 + payload.size + extraLength).order(ByteOrder.LITTLE_ENDIAN)
        message.put(type.code.toByte()).putInt(payload.size + extraLength).put(payload)
        extra?.let { message.put(it) }
        try {
            // One write per message: the accessory driver sends what it is given.
            out.write(message.array())
        } catch (e: IOException) {
            say("write failed: $e")
            close()
        }
    }

    private fun readLoop(input: FileInputStream) {
        // The accessory driver wants reads of at least its packet buffer (16 KiB).
        val buffer = ByteArray(16384)
        val pending = java.io.ByteArrayOutputStream()
        try {
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                pending.write(buffer, 0, n)
                var bytes = pending.toByteArray()
                var at = 0
                while (bytes.size - at >= 5) {
                    val length = ByteBuffer.wrap(bytes, at + 1, 4).order(ByteOrder.LITTLE_ENDIAN).int
                    if (bytes.size - at - 5 < length) break
                    handle(bytes[at].toInt().toChar(), bytes.copyOfRange(at + 5, at + 5 + length))
                    at += 5 + length
                }
                pending.reset()
                pending.write(bytes, at, bytes.size - at)
            }
        } catch (e: IOException) {
            say("read ended: $e")
        }
        close()
    }

    private fun handle(type: Char, payload: ByteArray) {
        when (type) {
            'P' -> send('Q', payload)
            'S' -> {
                val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
                val (w, h, fps, bitrate) = listOf(b.int, b.int, b.int, b.int)
                say("start ${w}x$h at $fps fps, $bitrate bit/s")
                cameraHandler.post { start(w, h, fps, bitrate) }
            }
            else -> say("unknown message '$type' (${payload.size} bytes)")
        }
    }

    /** Back camera -> encoder surface -> 'V' messages. */
    private fun start(width: Int, height: Int, fps: Int, bitrate: Int) {
        stop()
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            say("no camera permission")
            return
        }
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            // No B-frames: every access unit decodes in arrival order.
            setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            // Config (SPS/PPS) again with each key frame, so a host can join late.
            setInteger(MediaFormat.KEY_PREPEND_HEADER_TO_SYNC_FRAMES, 1)
        }
        val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        codec.setCallback(object : MediaCodec.Callback() {
            override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {}
            override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
                val data = codec.getOutputBuffer(index) ?: return
                data.position(info.offset).limit(info.offset + info.size)
                var flags = 0
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) flags = flags or 1
                if (info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0) flags = flags or 2
                val head = ByteBuffer.allocate(9).order(ByteOrder.LITTLE_ENDIAN)
                    .putLong(info.presentationTimeUs).put(flags.toByte())
                send('V', head.array(), data)
                framesSent += 1
                bytesSent += info.size
                codec.releaseOutputBuffer(index, false)
                if (framesSent % 150 == 0L) say("sent $framesSent frames, ${bytesSent / 1024} KiB")
            }
            override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) = say("encoder: $e")
            override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) = say("encoder format: $format")
        }, cameraHandler)
        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        val surface: Surface = codec.createInputSurface()
        codec.start()
        encoder = codec

        val manager = getSystemService(CameraManager::class.java)
        val id = manager.cameraIdList.firstOrNull {
            manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) ==
                CameraCharacteristics.LENS_FACING_BACK
        } ?: run {
            say("no back camera")
            return
        }
        try {
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    camera = device
                    val request = device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                        addTarget(surface)
                        set(android.hardware.camera2.CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
                    }
                    device.createCaptureSession(SessionConfiguration(
                        SessionConfiguration.SESSION_REGULAR,
                        listOf(OutputConfiguration(surface)),
                        { cameraHandler.post(it) },
                        object : CameraCaptureSession.StateCallback() {
                            override fun onConfigured(session: CameraCaptureSession) {
                                session.setRepeatingRequest(request.build(), null, cameraHandler)
                                say("camera $id streaming")
                            }
                            override fun onConfigureFailed(session: CameraCaptureSession) =
                                say("camera refused ${width}x$height")
                        },
                    ))
                }
                override fun onDisconnected(device: CameraDevice) { device.close() }
                override fun onError(device: CameraDevice, error: Int) { say("camera error $error"); device.close() }
            }, cameraHandler)
        } catch (e: SecurityException) {
            say("camera: $e")
        }
    }

    private fun stop() {
        camera?.close()
        camera = null
        encoder?.let {
            try { it.stop() } catch (_: IllegalStateException) {}
            it.release()
        }
        encoder = null
    }

    private fun close() {
        cameraHandler.post { stop() }
        try { link?.close() } catch (_: IOException) {}
        link = null
        output = null
        say("link closed")
    }

    override fun onDestroy() {
        close()
        cameraThread.quitSafely()
        super.onDestroy()
    }
}

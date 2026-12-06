package io.github.sjvrensburg.squigl

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Bundle
import android.os.Handler
import android.util.Log
import android.util.Range
import android.view.Surface
import java.nio.ByteBuffer

private const val TAG = "squigl"

/**
 * One camera running into one H.264 encoder: what a [Start] asks for. Everything
 * here happens on [handler]'s thread, the events included.
 */
class CameraStream(
    private val context: Context,
    private val handler: Handler,
    private val request: Start,
    private val events: Events,
) {
    interface Events {
        /** The camera is running at this size; [state] came just before. */
        fun started(width: Int, height: Int)
        fun state(zoom: Float?, torch: Boolean?)
        /** One access unit, valid until this returns. */
        fun video(ptsUs: Long, flags: Int, data: ByteBuffer)
        /** The stream is over, or never began: [code] is one of wire.rs's. */
        fun failed(code: String, message: String)
    }

    private var encoder: MediaCodec? = null
    private var surface: Surface? = null
    private var camera: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var capture: CaptureRequest.Builder? = null
    private var zoomRange: Pair<Float, Float>? = null
    private var hasTorch = false
    private var zoom = 1f
    private var torch = false
    private var closed = false

    fun open() {
        if (context.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            return fail("permission", "the app may not use the camera")
        }
        val manager = context.getSystemService(CameraManager::class.java)
        val characteristics = try {
            if (request.camera !in manager.cameraIdList) {
                return fail("no-such-camera", "no camera \"${request.camera}\"")
            }
            manager.getCameraCharacteristics(request.camera)
        } catch (e: CameraAccessException) {
            return fail("error", "camera ${request.camera}: ${e.message}")
        }
        val (width, height) = Cameras.choose(Cameras.sizes(characteristics), request.width, request.height)
            ?: return fail("no-such-size", "camera ${request.camera} has no size the encoder takes")
        zoomRange = Cameras.zoom(characteristics)
        hasTorch = Cameras.torch(characteristics)
        zoom = zoomRange?.let { 1f.coerceIn(it.first, it.second) } ?: 1f

        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, request.bitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, request.fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            // No B-frames: every access unit decodes in arrival order.
            setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            // The parameter sets again with each key frame, so a decoder can start
            // at any of them (and a recording at its first).
            setInteger(MediaFormat.KEY_PREPEND_HEADER_TO_SYNC_FRAMES, 1)
        }
        try {
            val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            encoder = codec
            codec.setCallback(EncoderOutput(), handler)
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            surface = codec.createInputSurface()
            codec.start()
        } catch (e: Exception) {
            return fail("encoder", "no H.264 encoder at ${width}x$height: $e")
        }

        try {
            manager.openCamera(request.camera, { handler.post(it) }, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    if (closed) return device.close()
                    camera = device
                    configure(device, characteristics, width, height)
                }
                override fun onDisconnected(device: CameraDevice) {
                    // Another app took it, or the phone's policy did.
                    fail("camera-in-use", "the camera was taken away")
                }
                override fun onError(device: CameraDevice, error: Int) {
                    when (error) {
                        ERROR_CAMERA_IN_USE, ERROR_MAX_CAMERAS_IN_USE ->
                            fail("camera-in-use", "another app has the camera")
                        ERROR_CAMERA_DISABLED -> fail("permission", "the camera is disabled on this phone")
                        else -> fail("error", "camera error $error")
                    }
                }
            })
        } catch (e: CameraAccessException) {
            when (e.reason) {
                CameraAccessException.CAMERA_IN_USE, CameraAccessException.MAX_CAMERAS_IN_USE ->
                    fail("camera-in-use", "another app has the camera")
                CameraAccessException.CAMERA_DISABLED -> fail("permission", "the camera is disabled on this phone")
                else -> fail("error", "camera: ${e.message}")
            }
        } catch (e: SecurityException) {
            fail("permission", "the app may not use the camera")
        }
    }

    private fun configure(device: CameraDevice, characteristics: CameraCharacteristics, width: Int, height: Int) {
        val target = surface ?: return
        try {
            val builder = device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD)
            builder.addTarget(target)
            // The steadiest rate the camera has that tops out where asked.
            characteristics.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
                ?.filter { it.upper == request.fps }
                ?.maxByOrNull { it.lower }
                ?.let { builder.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(it.lower, it.upper)) }
            capture = builder
            apply(builder)
            device.createCaptureSession(SessionConfiguration(
                SessionConfiguration.SESSION_REGULAR,
                listOf(OutputConfiguration(target)),
                { handler.post(it) },
                object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(configured: CameraCaptureSession) {
                        if (closed) return
                        session = configured
                        // The state first, so it is known once the start is answered.
                        report()
                        events.started(width, height)
                        repeat()
                    }
                    override fun onConfigureFailed(configured: CameraCaptureSession) =
                        fail("no-such-size", "the camera refused ${width}x$height")
                },
            ))
        } catch (e: Exception) {
            fail("error", "camera: $e")
        }
    }

    private fun apply(builder: CaptureRequest.Builder) {
        if (zoomRange != null) builder.set(CaptureRequest.CONTROL_ZOOM_RATIO, zoom)
        if (hasTorch) {
            builder.set(
                CaptureRequest.FLASH_MODE,
                if (torch) CameraMetadata.FLASH_MODE_TORCH else CameraMetadata.FLASH_MODE_OFF,
            )
        }
    }

    private fun repeat() {
        val builder = capture ?: return
        try {
            session?.setRepeatingRequest(builder.build(), null, handler)
        } catch (e: Exception) {
            fail("error", "camera: $e")
        }
    }

    private fun report() =
        events.state(if (zoomRange != null) zoom else null, if (hasTorch) torch else null)

    /** Zooms to [ratio], or as near as the camera goes, and reports where it is. */
    fun setZoom(ratio: Float) {
        val range = zoomRange
        if (range != null && !closed && !ratio.isNaN()) {
            zoom = ratio.coerceIn(range.first, range.second)
            capture?.let { apply(it) }
            if (session != null) repeat()
        }
        if (!closed) report()
    }

    fun setTorch(on: Boolean) {
        if (hasTorch && !closed) {
            torch = on
            capture?.let { apply(it) }
            if (session != null) repeat()
        }
        if (!closed) report()
    }

    /** The next frame as a key frame: a decoder lost its place, or frames were dropped. */
    fun keyFrame() {
        try {
            encoder?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
        } catch (e: IllegalStateException) {
            Log.w(TAG, "no key frame: $e")
        }
    }

    private fun fail(code: String, message: String) {
        if (closed) return
        Log.w(TAG, "stream failed ($code): $message")
        close()
        events.failed(code, message)
    }

    /** Lets go of the camera and the encoder. Nothing is reported after this. */
    fun close() {
        if (closed) return
        closed = true
        try { session?.close() } catch (_: Exception) {}
        try { camera?.close() } catch (_: Exception) {}
        encoder?.let {
            try { it.stop() } catch (_: IllegalStateException) {}
            it.release()
        }
        surface?.release()
        session = null
        camera = null
        encoder = null
        surface = null
    }

    private inner class EncoderOutput : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {}

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            if (closed) return
            try {
                val data = codec.getOutputBuffer(index)
                if (data != null && info.size > 0) {
                    data.position(info.offset).limit(info.offset + info.size)
                    var flags = 0
                    if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) flags = flags or Wire.FLAG_CONFIG
                    if (info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0) flags = flags or Wire.FLAG_KEY_FRAME
                    events.video(info.presentationTimeUs, flags, data)
                }
                codec.releaseOutputBuffer(index, false)
            } catch (e: IllegalStateException) {
                // The encoder was stopped under this callback.
                Log.d(TAG, "encoder output after stop: $e")
            }
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) =
            fail("encoder", "the encoder failed: ${e.diagnosticInfo}")

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {
            Log.i(TAG, "encoding $format")
        }
    }
}

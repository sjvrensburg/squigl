package io.github.sjvrensburg.squigl

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.camera2.CameraManager
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.util.Log
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import kotlin.concurrent.thread

private const val TAG = "squigl"
private const val CHANNEL = "camera"
private const val NOTIFICATION = 1

/** A computer that has taken nothing for this long has no squigl running. */
private const val STALL_MS = 5_000L

/**
 * The link to the computer and the camera it asks for. A foreground service of the
 * camera kind, so the camera goes on running when the screen is off or another app
 * is in front; started by [MainActivity] while it is on screen, as Android requires.
 *
 * Three threads: `squigl-usb-read` reads the computer's messages and hands them to
 * `squigl-camera`, which does everything (the camera, the encoder, the answers);
 * [Sender]'s thread writes.
 */
class LinkService : Service() {
    private val worker = HandlerThread("squigl-camera").apply { start() }
    private val handler = Handler(worker.looper)

    // All three belong to the worker thread once the link is open.
    private var link: ParcelFileDescriptor? = null
    private var sender: Sender? = null
    private var stream: CameraStream? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            startForeground(NOTIFICATION, notification(streaming = false), ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA)
        } catch (e: Exception) {
            // Not on screen, or the camera is not allowed: the activity sorts it out.
            Log.w(TAG, "not started in the foreground: $e")
            stopSelf()
            return START_NOT_STICKY
        }
        when (intent?.action) {
            ACTION_STOP -> handler.post { close(R.string.stopped, tell = true) }
            else -> {
                val accessory = intent?.let { accessoryOf(it) }
                if (accessory == null) stopSelf() else handler.post { open(accessory) }
            }
        }
        return START_NOT_STICKY
    }

    private fun open(accessory: UsbAccessory) {
        if (link != null) return
        val usb = getSystemService(UsbManager::class.java)
        val pfd = try {
            usb.openAccessory(accessory)
        } catch (e: Exception) {
            Log.w(TAG, "the accessory did not open: $e")
            null
        }
        if (pfd == null) {
            close(R.string.link_lost, tell = false)
            return
        }
        link = pfd
        sender = Sender(FileOutputStream(pfd.fileDescriptor)) { e ->
            Log.i(TAG, "write ended: $e")
            handler.post { close(R.string.link_lost, tell = false) }
        }
        thread(name = "squigl-usb-read") { read(pfd) }
        LinkState.set(LinkState.State.Connected)
        handler.postDelayed(::watch, 1_000)
        Log.i(TAG, "linked to ${accessory.manufacturer} ${accessory.model} ${accessory.version}")
    }

    private fun read(pfd: ParcelFileDescriptor) {
        // The accessory driver wants reads of at least its own buffer, 16 KiB.
        val buffer = ByteArray(16 * 1024)
        val incoming = Reassembler()
        val input = FileInputStream(pfd.fileDescriptor)
        try {
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                incoming.feed(buffer, n)
                while (true) {
                    val message = incoming.next() ?: break
                    handler.post { handle(message) }
                }
            }
        } catch (e: IOException) {
            Log.i(TAG, "read ended: $e")
        } catch (e: WireException) {
            Log.w(TAG, "the link is out of step: ${e.message}")
        }
        handler.post { if (link === pfd) close(R.string.link_lost, tell = false) }
    }

    private fun handle(message: FromHost) {
        val out = sender ?: return
        when (message) {
            is FromHost.Reset -> {
                stopStream()
                out.control(Wire.reset(message.token))
                out.control(hello())
            }
            is FromHost.Begin -> {
                stopStream()
                Log.i(TAG, "asked for ${message.start}")
                stream = CameraStream(this, handler, message.start, StreamEvents(out)).also { it.open() }
            }
            FromHost.Stop -> stopStream()
            FromHost.KeyFrame -> stream?.keyFrame()
            is FromHost.SetZoom -> stream?.setZoom(message.ratio)
            is FromHost.SetTorch -> stream?.setTorch(message.on)
            is FromHost.Ping -> out.control(Wire.pong(message.value))
            is FromHost.Unknown -> Log.d(TAG, "a message of kind ${message.kind}, not known here")
        }
    }

    private fun hello(): ByteArray {
        val version = try {
            packageManager.getPackageInfo(packageName, 0).versionName ?: "?"
        } catch (e: Exception) {
            "?"
        }
        return Wire.hello(
            version,
            "${Build.MANUFACTURER} ${Build.MODEL}",
            Build.VERSION.SDK_INT,
            Cameras.list(getSystemService(CameraManager::class.java)),
        )
    }

    private inner class StreamEvents(private val out: Sender) : CameraStream.Events {
        override fun started(width: Int, height: Int) {
            out.control(Wire.started(width, height))
            LinkState.set(LinkState.State.Streaming(width, height))
            notify(streaming = true)
        }

        override fun state(zoom: Float?, torch: Boolean?) = out.control(Wire.cameraState(zoom, torch))

        override fun video(ptsUs: Long, flags: Int, data: ByteBuffer) {
            if (!out.video(Wire.video(ptsUs, flags, data), key = flags != 0)) stream?.keyFrame()
        }

        override fun failed(code: String, message: String) {
            stream = null
            out.dropVideo()
            out.control(Wire.failure(code, message))
            idle()
        }
    }

    private fun stopStream() {
        val running = stream ?: return
        stream = null
        running.close()
        sender?.dropVideo()
        idle()
    }

    private fun idle() {
        if (link != null) {
            LinkState.set(LinkState.State.Connected)
            notify(streaming = false)
        }
    }

    /** Once a second: a computer that stopped taking video gets the camera back. */
    private fun watch() {
        val out = sender ?: return
        if (stream != null && out.stalledMs() > STALL_MS) {
            Log.i(TAG, "the computer has taken nothing for ${out.stalledMs()} ms: camera off")
            stopStream()
        }
        handler.postDelayed(::watch, 1_000)
    }

    /** Ends the link; [tell] says so to the computer first (it was the person's doing). */
    private fun close(note: Int, tell: Boolean) {
        stream?.close()
        stream = null
        val out = sender
        val pfd = link
        sender = null
        link = null
        if (tell && out != null) {
            out.dropVideo()
            out.control(Wire.failure("stopped", "stopped on the phone"))
            // A moment for it to leave, if the computer is listening at all.
            Thread.sleep(150)
        }
        out?.close()
        try { pfd?.close() } catch (_: IOException) {}
        LinkState.set(LinkState.State.Idle(note))
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        handler.post {
            if (link != null) close(R.string.link_lost, tell = false)
            worker.quitSafely()
        }
        super.onDestroy()
    }

    private fun notification(streaming: Boolean): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, getString(R.string.channel), NotificationManager.IMPORTANCE_LOW),
            )
        }
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val stop = PendingIntent.getService(
            this, 1, Intent(this, LinkService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_camera)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(getString(if (streaming) R.string.notification_streaming else R.string.notification_idle))
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, getString(R.string.stop), stop).build())
            .build()
    }

    private fun notify(streaming: Boolean) {
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION, notification(streaming))
    }

    companion object {
        const val ACTION_STOP = "io.github.sjvrensburg.squigl.STOP"

        @Suppress("DEPRECATION")
        fun accessoryOf(intent: Intent): UsbAccessory? =
            if (Build.VERSION.SDK_INT >= 33) {
                intent.getParcelableExtra(UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java)
            } else {
                intent.getParcelableExtra(UsbManager.EXTRA_ACCESSORY)
            }

        fun start(context: Context, accessory: UsbAccessory) {
            context.startForegroundService(
                Intent(context, LinkService::class.java).putExtra(UsbManager.EXTRA_ACCESSORY, accessory),
            )
        }

        fun stop(context: Context) {
            context.startService(Intent(context, LinkService::class.java).setAction(ACTION_STOP))
        }
    }
}

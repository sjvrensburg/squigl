package io.github.sjvrensburg.squigl

import android.Manifest
import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

private const val ACTION_PERMISSION = "io.github.sjvrensburg.squigl.ACCESSORY_PERMISSION"

/**
 * The app's one screen: where the link is, in words, and one button for whatever
 * can be done about it. Android starts it when squigl on the computer puts the
 * phone into accessory mode (the manifest's accessory filter); it gets the camera
 * allowed and hands the accessory to [LinkService].
 */
class MainActivity : Activity() {
    private lateinit var status: TextView
    private lateinit var button: Button

    /** The camera was asked for and refused: asking again shows nothing. */
    private var cameraRefused = false
    /** Android was told not to let the app at this accessory. */
    private var accessoryRefused = false

    private val watcher: (LinkState.State) -> Unit = { show() }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val pad = (24 * resources.displayMetrics.density).toInt()
        val heading = TextView(this).apply {
            setText(R.string.heading)
            textSize = 28f
            setPadding(0, 0, 0, pad)
        }
        status = TextView(this).apply {
            textSize = 20f
            setLineSpacing(0f, 1.2f)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        button = Button(this).apply {
            textSize = 20f
            minHeight = (56 * resources.displayMetrics.density).toInt()
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
            fitsSystemWindows = true
            addView(heading)
            addView(status)
            addView(button, LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = pad; gravity = Gravity.START })
        }
        setContentView(ScrollView(this).apply { addView(column) })
        take(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        take(intent)
    }

    override fun onStart() {
        super.onStart()
        LinkState.watch(watcher)
    }

    override fun onResume() {
        super.onResume()
        // Back from Settings, perhaps with the camera allowed.
        if (hasCamera()) cameraRefused = false
        connect()
        show()
    }

    override fun onStop() {
        LinkState.unwatch(watcher)
        super.onStop()
    }

    /** An intent that may bring an accessory, or Android's answer about one. */
    private fun take(intent: Intent) {
        if (intent.action == ACTION_PERMISSION) {
            accessoryRefused = !intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
        } else if (intent.action == UsbManager.ACTION_USB_ACCESSORY_ATTACHED) {
            accessoryRefused = false
            // Plugged in afresh: whatever ended the last link is over.
            if (LinkState.state is LinkState.State.Idle) LinkState.set(LinkState.State.Idle())
        }
    }

    private fun hasCamera() =
        checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    private fun accessory(): UsbAccessory? =
        getSystemService(UsbManager::class.java).accessoryList?.firstOrNull()

    /** The person stopped the link here: it stays stopped until they say otherwise. */
    private fun stoppedHere() =
        (LinkState.state as? LinkState.State.Idle)?.note == R.string.stopped

    /** Does the next thing towards a link, if there is one to do without asking. */
    private fun connect(again: Boolean = false) {
        if (LinkState.state !is LinkState.State.Idle || (stoppedHere() && !again)) return
        val accessory = accessory() ?: return
        if (!hasCamera()) {
            if (!cameraRefused) askForCamera()
            return
        }
        val usb = getSystemService(UsbManager::class.java)
        if (usb.hasPermission(accessory)) {
            LinkService.start(this, accessory)
        } else if (!accessoryRefused) {
            // Opened from the launcher, not by the attach dialog: ask.
            val answer = PendingIntent.getActivity(
                this, 0,
                Intent(this, MainActivity::class.java).setAction(ACTION_PERMISSION),
                PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            accessoryRefused = true // until Android says otherwise: ask once
            usb.requestPermission(accessory, answer)
        }
    }

    private fun askForCamera() {
        val wanted = mutableListOf(Manifest.permission.CAMERA)
        if (Build.VERSION.SDK_INT >= 33) wanted.add(Manifest.permission.POST_NOTIFICATIONS)
        requestPermissions(wanted.toTypedArray(), 1)
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) {
        cameraRefused = !hasCamera()
        connect()
        show()
    }

    private fun show() {
        val state = LinkState.state
        var action: Pair<Int, () -> Unit>? = null
        status.text = when {
            state is LinkState.State.Streaming -> {
                action = R.string.stop to { LinkService.stop(this) }
                getString(R.string.streaming, state.width, state.height)
            }
            state is LinkState.State.Connected -> {
                action = R.string.stop to { LinkService.stop(this) }
                getString(R.string.connected)
            }
            !hasCamera() && cameraRefused -> {
                action = R.string.open_settings to {
                    startActivity(
                        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)),
                    )
                }
                getString(R.string.camera_refused)
            }
            !hasCamera() -> {
                action = R.string.allow_camera to { askForCamera() }
                getString(R.string.needs_camera)
            }
            stoppedHere() -> {
                if (accessory() != null) action = R.string.connect_again to { connect(again = true) }
                getString(R.string.stopped)
            }
            accessory() != null && accessoryRefused -> getString(R.string.accessory_refused)
            accessory() != null -> getString(R.string.needs_accessory)
            state is LinkState.State.Idle && state.note != 0 ->
                getString(state.note) + "\n\n" + getString(R.string.waiting)
            else -> getString(R.string.waiting)
        }
        val chosen = action
        if (chosen == null) {
            button.visibility = View.GONE
        } else {
            button.visibility = View.VISIBLE
            button.setText(chosen.first)
            button.setOnClickListener { chosen.second() }
        }
    }
}

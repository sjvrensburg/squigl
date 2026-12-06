package io.github.sjvrensburg.squigl.spike

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import android.provider.Settings
import android.util.Log

/**
 * A test aid, not part of the link: turns USB debugging back on after a while, so a
 * test can switch it off over adb (which then has no way back in) with nobody at the
 * phone.
 *
 *     adb shell pm grant io.github.sjvrensburg.squigl.spike android.permission.WRITE_SECURE_SETTINGS
 *     adb shell am broadcast -n io.github.sjvrensburg.squigl.spike/.RestoreDebugging -a arm --ei minutes 10
 *     adb shell settings put global adb_enabled 0
 */
class RestoreDebugging : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            "arm" -> {
                val minutes = intent.getIntExtra("minutes", 10)
                val fire = PendingIntent.getBroadcast(
                    context, 0,
                    Intent(context, RestoreDebugging::class.java).setAction("fire"),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
                context.getSystemService(AlarmManager::class.java).setAndAllowWhileIdle(
                    AlarmManager.ELAPSED_REALTIME_WAKEUP,
                    SystemClock.elapsedRealtime() + minutes * 60_000L,
                    fire,
                )
                Log.i(TAG, "USB debugging will be turned on in $minutes min")
            }
            "fire" -> try {
                Settings.Global.putInt(context.contentResolver, Settings.Global.ADB_ENABLED, 1)
                Log.i(TAG, "USB debugging turned on")
            } catch (e: SecurityException) {
                Log.e(TAG, "could not turn USB debugging on: $e")
            }
        }
    }

    private companion object {
        const val TAG = "squigl-spike"
    }
}

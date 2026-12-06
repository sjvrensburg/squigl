package io.github.sjvrensburg.squigl

import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.media.MediaCodec
import android.util.Log

private const val TAG = "squigl"

/** The phone's cameras as the hello lists them. */
object Cameras {
    /** The sizes of [characteristics]' camera the encoder takes, largest first. */
    fun sizes(characteristics: CameraCharacteristics): List<Pair<Int, Int>> {
        val map = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            ?: return emptyList()
        val all = map.getOutputSizes(MediaCodec::class.java) ?: return emptyList()
        return all
            .filter { it.width % 2 == 0 && it.height % 2 == 0 }
            .map { it.width to it.height }
            .distinct()
            .sortedByDescending { it.first.toLong() * it.second }
    }

    fun zoom(characteristics: CameraCharacteristics): Pair<Float, Float>? =
        characteristics.get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)
            ?.takeIf { it.upper > it.lower }
            ?.let { it.lower to it.upper }

    fun torch(characteristics: CameraCharacteristics): Boolean =
        characteristics.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true

    fun list(manager: CameraManager): List<CameraInfo> =
        manager.cameraIdList.mapNotNull { id ->
            try {
                val c = manager.getCameraCharacteristics(id)
                val lens = when (c.get(CameraCharacteristics.LENS_FACING)) {
                    CameraCharacteristics.LENS_FACING_BACK -> Lens.BACK
                    CameraCharacteristics.LENS_FACING_FRONT -> Lens.FRONT
                    else -> Lens.EXTERNAL
                }
                val sizes = sizes(c)
                if (sizes.isEmpty()) null else CameraInfo(id, lens, sizes, zoom(c), torch(c))
            } catch (e: Exception) {
                Log.w(TAG, "camera $id not listed: $e")
                null
            }
        }

    /**
     * The size to run at for one asked for: that size if the camera has it, else
     * the largest with no more pixels, else the smallest there is.
     */
    fun choose(sizes: List<Pair<Int, Int>>, width: Int, height: Int): Pair<Int, Int>? {
        if ((width to height) in sizes) return width to height
        val asked = width.toLong() * height
        return sizes.firstOrNull { it.first.toLong() * it.second <= asked } ?: sizes.lastOrNull()
    }
}

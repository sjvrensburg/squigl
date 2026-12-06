package io.github.sjvrensburg.squigl

import android.os.Handler
import android.os.Looper

/** Where the link is, for the screen: set by [LinkService], watched by [MainActivity]. */
object LinkState {
    sealed interface State {
        /** No computer. [note] is why the last link ended, as a string resource, or 0. */
        data class Idle(val note: Int = 0) : State
        data object Connected : State
        data class Streaming(val width: Int, val height: Int) : State
    }

    @Volatile var state: State = State.Idle()
        private set

    private val main = Handler(Looper.getMainLooper())
    private val watchers = mutableSetOf<(State) -> Unit>()

    /** From any thread. */
    fun set(next: State) {
        state = next
        main.post { watchers.forEach { it(next) } }
    }

    /** Main thread only, as [unwatch] is. */
    fun watch(watcher: (State) -> Unit) {
        watchers.add(watcher)
        watcher(state)
    }

    fun unwatch(watcher: (State) -> Unit) {
        watchers.remove(watcher)
    }
}

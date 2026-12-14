package jensen.poem.ui.components

import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.dp
import kotlin.math.abs

/** Edge-only fallback for devices without system gesture navigation. Child controls keep interior swipes. */
@Composable
internal fun BackNavigationArea(enabled: Boolean, content: @Composable () -> Unit) {
    val dispatcher = LocalOnBackPressedDispatcherOwner.current?.onBackPressedDispatcher
    Box(Modifier.fillMaxSize().pointerInput(enabled, dispatcher) {
        if (!enabled) return@pointerInput
        val edge = 24.dp.toPx()
        val distance = 80.dp.toPx()
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false)
            val direction = when {
                down.position.x <= edge -> 1
                down.position.x >= size.width - edge -> -1
                else -> return@awaitEachGesture
            }
            var claimed = false
            while (true) {
                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                val dx = (change.position.x - down.position.x) * direction
                val dy = abs(change.position.y - down.position.y)
                if (!claimed && (change.isConsumed || dy > viewConfiguration.touchSlop && dy > abs(dx))) break
                if (dx >= distance && dx > dy * 2) claimed = true
                if (claimed) change.consume()
                if (!change.pressed) {
                    if (claimed && dx >= distance && dx > dy * 2) dispatcher?.onBackPressed()
                    break
                }
            }
        }
    }) { content() }
}

package jensen.poem.ui

import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipe
import androidx.test.ext.junit.runners.AndroidJUnit4
import jensen.poem.ui.components.BackNavigationArea
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class BackNavigationAreaTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    @Test fun systemButtonAndBothEdgesUseTheSameNestedBackAction() {
        var calls = 0
        compose.setContent {
            BackHandler { calls += 100 }
            BackNavigationArea(enabled = true) {
                BackHandler { calls++ }
                Box(Modifier.fillMaxSize().testTag("back-surface"))
            }
        }
        compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }
        compose.runOnIdle { assertEquals(1, calls) }
        compose.onNodeWithTag("back-surface").performTouchInput {
            swipe(Offset(2f, height / 2f), Offset(width * .8f, height / 2f))
        }
        compose.runOnIdle { assertEquals(2, calls) }
        compose.onNodeWithTag("back-surface").performTouchInput {
            swipe(Offset(width - 2f, height / 2f), Offset(width * .2f, height / 2f))
        }
        compose.runOnIdle { assertEquals(3, calls) }
        compose.onNodeWithTag("back-surface").performTouchInput {
            swipe(Offset(width * .25f, height / 2f), Offset(width * .75f, height / 2f))
        }
        compose.runOnIdle { assertEquals(3, calls) }
    }
}

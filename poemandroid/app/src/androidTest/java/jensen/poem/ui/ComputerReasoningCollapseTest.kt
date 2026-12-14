package jensen.poem.ui

import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Rule
import org.junit.rules.RuleChain
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ComputerReasoningCollapseTest {
    val compose = createAndroidComposeRule<PoemUiTestActivity>()
    @get:Rule val ui: RuleChain = RuleChain.outerRule(ForegroundUiRule()).around(compose)

    @Test fun streamingReasoningCanCollapseAndStaysCollapsedAsTextArrives() {
        val text = mutableStateOf("reasoning first chunk")
        val live = mutableStateOf(true)
        compose.setContent { ReasoningRow(text.value, live.value) }
        compose.onNodeWithText(text.value).assertExists()
        compose.onAllNodes(hasClickAction()).onFirst().performClick()
        compose.onNodeWithText(text.value).assertDoesNotExist()
        compose.runOnIdle { text.value = "reasoning second chunk" }
        compose.onNodeWithText(text.value).assertDoesNotExist()
        compose.onAllNodes(hasClickAction()).onFirst().performClick()
        compose.onNodeWithText(text.value).assertExists()
        compose.runOnIdle { live.value = false }
        compose.onNodeWithText(text.value).assertExists()
    }
}

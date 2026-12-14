package jensen.poem.ui

import androidx.activity.ComponentActivity
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import jensen.poem.ChineseUi
import jensen.poem.core.agent.GoalChecklist
import jensen.poem.core.agent.RunProgress
import jensen.poem.core.agent.TaskState
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.PoemTheme
import org.junit.Rule
import org.junit.rules.RuleChain
import org.junit.Test
import org.junit.runner.RunWith
import jensen.poem.chat.ui.ChatViewModel
import jensen.poem.chat.ui.Exchange
import jensen.poem.chat.ui.ExchangeStatus
import jensen.poem.chat.ui.WorkBlock

@RunWith(AndroidJUnit4::class)
class TaskGoalProgressTest {
    @get:Rule(order = Int.MIN_VALUE) val chinese = ChineseUi()
    val compose = createAndroidComposeRule<ComponentActivity>()
    @get:Rule val ui: RuleChain = RuleChain.outerRule(ForegroundUiRule()).around(compose)

    @Test fun cardKeepsActionAndExpandsTheLastConfirmedGoals() {
        val items = listOf("确认地址", "核实店名", "给出推荐")
        fun running(ids: Set<Int>, stale: Boolean, action: String): Exchange {
            val progress = RunProgress.Task("", ids.size, items.size, null, GoalChecklist(items, ids, stale))
            return ChatViewModel.reduce(Exchange("找咖啡馆", emptyList(), ExchangeStatus.Working, true, "coffee"),
                TaskState.Running(4, action, "phone_observe", progress, narration = action))
        }
        val ex = mutableStateOf(running(setOf(1), false, "打开店铺页"))
        compose.setContent { PoemAppTheme { WorkBlock(ex.value, emptyList(), true, false) {} } }
        compose.onNodeWithText("打开店铺页").assertIsDisplayed()
        compose.onNodeWithText("已确认目标 1/3").performClick()
        compose.onNodeWithText("✓  确认地址").assertIsDisplayed()
        compose.onNodeWithText("○  核实店名").assertIsDisplayed()
        compose.runOnIdle { ex.value = running(setOf(1, 2), true, "整理五篇笔记") }
        compose.onNodeWithText("整理五篇笔记").assertIsDisplayed()
        compose.onNodeWithText("上次确认 2/3").assertIsDisplayed()
        compose.onNodeWithText("✓  核实店名").assertIsDisplayed()
        compose.onNodeWithText("○  给出推荐").assertIsDisplayed()
        compose.onNodeWithText("上次确认 2/3").performClick()
        compose.onNodeWithText("○  给出推荐").assertDoesNotExist()
    }
}

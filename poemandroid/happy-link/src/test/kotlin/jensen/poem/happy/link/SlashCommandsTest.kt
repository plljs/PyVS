package jensen.poem.happy.link

import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test

class SlashCommandsTest {
    @Test fun liveControlsCannotRunArbitraryCommandsOutsideTheQueue() {
        assertEquals("goal" to "pause", SlashCommands.liveControl("/goal pause"))
        assertEquals("compose" to "status", SlashCommands.liveControl("/compose status"))
        assertNull(SlashCommands.liveControl("/goal 新建目标"))
        assertNull(SlashCommands.liveControl("/clear"))
        assertNull(SlashCommands.liveControl("/goal pause extra"))
    }
    @Test fun desktopCatalogPreservesAliasesAndPluginCommands() {
        val commands = SlashCommand.parseAll(Json.parseToJsonElement("""[
            {"name":"model","description":"选择模型","aliases":["m"],"plugin":false},
            {"name":"tools:review","description":"审查代码","aliases":[],"plugin":true}
        ]"""))!!
        assertEquals("model", SlashCommands.matching(commands, "M").single().name)
        assertEquals("model", SlashCommands.invocation("/M provider/model", commands)?.command?.name)
        assertEquals("provider/model", SlashCommands.invocation("/M provider/model", commands)?.arguments)
        assertEquals("tools:review", SlashCommands.matching(commands, "tools:").single().name)
        assertNull(SlashCommands.invocation("/workspace/main.kt", commands))
        assertEquals(commands, SlashCommand.parseAll(SlashCommand.json(commands)))
    }

    @Test fun commandResultsSurviveHistoryButSystemPromptsStayHidden() {
        val command = Json.parseToJsonElement("""{"id":"cmd","role":"system","status":"command","content":"模型已切换","timestamp":123}""")
        val message = DesktopMessages.parse(command as kotlinx.serialization.json.JsonObject)!!
        assertEquals("agent", message.role)
        assertEquals("模型已切换", message.text)
        val control = kotlinx.serialization.json.JsonObject(command + ("id" to kotlinx.serialization.json.JsonPrimitive("poem-control-123")))
        assertEquals("command-control", DesktopMessages.parse(control)?.status)
        val system = Json.parseToJsonElement("""{"id":"hidden","role":"system","status":"complete","content":"system instructions"}""")
        assertNull(DesktopMessages.parse(system as kotlinx.serialization.json.JsonObject))
    }
}

package jensen.poem.happy.link

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class DesktopMessagesTest {
    private fun parse(fields: String) = DesktopMessages.parse(Json.parseToJsonElement("""{"id":"m1","role":"assistant",$fields}""") as JsonObject)!!

    @Test fun historicalToolKeepsCommandAndStructuredOutput() {
        val message = parse(""""process_items":[{"type":"tool","tool":{"tool_use_id":"c1","tool_name":"Bash","input":{"command":"ls"},"success":true,"result":{"stdout":"README.md","exitCode":0}}}]""")
        val call = message.content.filterIsInstance<Block.ToolCall>().single()
        assertEquals("Ran ls", ComputerToolText.line(call).headline)
        assertTrue(ComputerToolText.line(call).detail!!.contains("README.md"))
        assertTrue(ComputerToolText.line(call).detail!!.contains("exitCode"))
    }

    @Test fun genericToolCallUnwrapsActualFunctionAndStringArguments() {
        val call = ComputerToolPayload.call("c1", "toolcall", "running",
            Json.parseToJsonElement("""{"function":{"name":"exec_command","arguments":"{\"command\":\"pwd\"}"}}"""), null)
        assertEquals("exec_command", call.name)
        assertEquals("Running pwd", ComputerToolText.line(call).headline)
    }

    @Test fun legacyRowsAreIncludedAndNotDuplicated() {
        val tool = """{"tool_use_id":"c1","tool_name":"Read","input":{"file_path":"a.kt"},"success":true,"result":"file contents"}"""
        val message = parse(""""tool_uses":[$tool],"tool_use":$tool""")
        assertEquals(1, message.content.filterIsInstance<Block.ToolCall>().size)
        assertTrue(ComputerToolText.line(message.content.filterIsInstance<Block.ToolCall>().single()).detail!!.contains("file contents"))
        assertEquals(1, parse(""""process_items":[{"type":"tool","tool":$tool}],"tool_uses":[$tool]""").content.size)
    }

    @Test fun failedToolsShowTheirError() {
        val call = parse(""""tool_use":{"tool_name":"Read","success":false,"error":"Permission denied","result":null}""").content.single() as Block.ToolCall
        assertTrue(ComputerToolText.line(call).failed)
        assertEquals("Permission denied", ComputerToolText.line(call).detail)
    }

    @Test fun liveGenericToolsKeepTheirActualNameAndOutput() {
        val mapper = RelayMapper()
        fun event(ev: String) = Json.parseToJsonElement("""{"role":"session","content":{"turn":"t1","role":"agent","ev":$ev}}""")
        mapper.feed(event("""{"t":"tool-call-start","call":"c1","name":"toolcall","args":{"name":"read_file","arguments":{"path":"README.md"}}}"""), "a", 0)
        val call = mapper.feed(event("""{"t":"tool-call-end","call":"c1","output":{"text":"hello"}}"""), "b", 0).messages.single().content.single() as Block.ToolCall
        assertEquals("read_file", call.name)
        assertTrue(ComputerToolText.line(call).detail!!.contains("hello"))
    }

    @Test fun largeInputDoesNotHideToolOutput() {
        val call = ComputerToolPayload.call("c1", "apply_patch", "completed",
            buildJsonObject { put("patch", "x".repeat(10000)) }, JsonPrimitive("Applied patch successfully"))
        assertTrue(ComputerToolText.line(call).detail!!.contains("Applied patch successfully"))
    }

    @Test fun consecutiveReasoningChunksStayInOneCollapsibleBlock() {
        val mapper = RelayMapper()
        fun event(text: String) = Json.parseToJsonElement("""{"role":"session","content":{"turn":"t1","role":"agent","ev":{"t":"text","thinking":true,"text":"$text"}}}""")
        mapper.feed(event("first "), "a", 0)
        val message = mapper.feed(event("second"), "b", 0).messages.single()
        assertEquals("first second", (message.content.single() as Block.Reasoning).text)
    }
}

package jensen.poem.ui

import jensen.poem.happy.link.Block
import jensen.poem.happy.link.Presentation
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class ComputerToolCodeTest {
    @Test fun highlightingKeepsOriginalPowerShellText() {
        val code = "\$path = 'C:\\demo'\nGet-Content \$path\n# comment"
        val highlighted = CodeHighlight.render(code, "powershell", jensen.poem.ui.theme.LightColors)
        assertEquals(code, highlighted.text)
        assertTrue(highlighted.spanStyles.size >= 4)
        assertTrue(CodeHighlight.render(code, "text", jensen.poem.ui.theme.LightColors).spanStyles.isEmpty())
    }

    @Test fun powershellKeepsFullCommandAndUnescapedOutput() {
        val command = "Get-Content 'C:\\demo\\main.kt'\nWrite-Host \"done\""
        val output = "x".repeat(6000) + "\n  end"
        val call = Block.ToolCall("1", "powershell", "completed", Presentation.Command(command, """{"stdout":${JsonPrimitive(output)},"exit_code":0}"""), buildJsonObject { put("command", command) })
        val sections = ComputerToolCode.sections(call)
        assertEquals("powershell", sections[0].language)
        assertEquals(command, sections[0].text)
        assertEquals(output, sections[1].text)
        assertEquals("json", sections[2].language)
    }

    @Test fun readPreservesLiteralMarkdownAndIndentation() {
        val text = "# title\n```kotlin\n  val x = 1\n```"
        val call = Block.ToolCall("2", "Read", "completed", null, buildJsonObject { put("file_path", "C:\\demo\\README.md") }, text)
        assertEquals(ToolCodeSection("markdown", text), ComputerToolCode.sections(call).last())
    }

    @Test fun nestedTextContentAndFileExtensionAreDecoded() {
        val call = Block.ToolCall("3", "read_file", "completed", null, buildJsonObject { put("path", "/src/main.kt") }, """{"content":[{"type":"text","text":"  val x = 1\n"}]}""")
        assertEquals(ToolCodeSection("kotlin", "  val x = 1\n"), ComputerToolCode.sections(call).last())
    }

    @Test fun runningCommandIsExpandableWithoutOutput() {
        assertEquals(listOf(ToolCodeSection("shell", "pwd")), ComputerToolCode.sections(Block.ToolCall("4", "exec_command", "running", Presentation.Command("pwd", null))))
    }

    @Test fun genericShellRecognizesPowerShellEnvironmentSyntax() {
        val call = Block.ToolCall("5", "Shell", "completed", Presentation.Command("Get-ChildItem \$env:USERPROFILE", null))
        assertEquals("powershell", ComputerToolCode.sections(call).first().language)
    }
}

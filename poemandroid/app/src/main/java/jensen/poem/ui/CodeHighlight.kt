package jensen.poem.ui

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import jensen.poem.ui.theme.PoemColors

/** Small bounded lexer for previews; unknown languages retain literal, selectable text. */
internal object CodeHighlight {
    private val commandName = Regex("[A-Za-z]+-[A-Za-z]+")
    private val tokens = Regex("\"(?:\\\\.|[^\"\\\\])*\"|'(?:\\\\.|[^'\\\\])*'|(?m:^[ \\t]*(?:#|//)[^\\r\\n]*)|\\$[A-Za-z_][\\w:]*|\\b\\d+(?:\\.\\d+)?\\b|\\b[A-Za-z_][\\w-]*\\b")
    private val keywords = setOf("if", "else", "elseif", "for", "foreach", "while", "do", "try", "catch", "finally", "return", "throw", "function", "param", "class", "interface", "object", "val", "var", "fun", "when", "in", "is", "as", "import", "package", "def", "from", "with", "async", "await", "const", "let", "export", "public", "private", "new", "null", "none", "true", "false", "switch", "case", "break", "continue", "using")
    fun render(code: String, language: String, colors: PoemColors): AnnotatedString {
        if (language in setOf("", "text", "output", "markdown", "md") || code.length > 80_000) return AnnotatedString(code)
        val result = AnnotatedString.Builder(code)
        if (language == "diff") {
            var offset = 0
            code.lineSequence().forEach { line ->
                val color = when { line.startsWith('+') -> colors.accent; line.startsWith('-') -> colors.bad; line.startsWith("@@") -> colors.ink3; else -> null }
                if (color != null && line.isNotEmpty()) result.addStyle(SpanStyle(color = color), offset, offset + line.length)
                offset += line.length + 1
            }
        } else tokens.findAll(code).forEach { match ->
            val token = match.value.trimStart()
            val color = when {
                token.startsWith('#') || token.startsWith("//") -> colors.ink3
                token.startsWith('"') || token.startsWith('\'') -> colors.accent
                token.startsWith('$') -> colors.warn
                token.firstOrNull()?.isDigit() == true -> colors.warn
                token.lowercase() in keywords || commandName.matches(token) -> colors.accent
                else -> null
            }
            if (color != null) result.addStyle(SpanStyle(color = color), match.range.first, match.range.last + 1)
        }
        return result.toAnnotatedString()
    }
}

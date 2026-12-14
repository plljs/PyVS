package jensen.poem.ui

import jensen.poem.R
import jensen.poem.i18n.tr

/** Network details belong in diagnostics, never in sign-in or settings messages. */
internal object UserFacingError {
    private val endpoint = Regex("""(?i)\b(?:https?|wss?)://[^\s<>"']+|\b(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?|\[[0-9a-fA-F:]+](?::\d+)?""")
    fun redact(message: String): String = endpoint.replace(message, "[server]")
    fun message(error: Exception): String = if (error is java.io.IOException)
        tr(R.string.account_err_network) else tr(R.string.ui_action_failed)
}

package jensen.poem.happy.link

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

data class EmailProof(val challengeId: String, val code: String)
data class EmailChallenge(val challengeId: String, val expiresIn: Int, val retryAfter: Int)

/** Same rules as the email recovery endpoint; do not apply to existing login passwords. */
fun validNewAccountPassword(value: String): Boolean = value.length in 8..64 &&
    value.any { it in 'a'..'z' || it in 'A'..'Z' } && value.any { it in '0'..'9' } &&
    value.none { it.isWhitespace() || it == '\uFEFF' }

fun validAccountEmail(value: String): Boolean {
    val email = value.trim().lowercase(java.util.Locale.ROOT)
    return email.length <= 128 && Regex("[a-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64}@[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?\\.[a-z]{2,63}").matches(email)
}

internal fun JsonObjectBuilder.putEmailProof(proof: EmailProof?) {
    if (proof != null) {
        put("emailChallengeId", proof.challengeId)
        put("emailCode", proof.code.trim())
    }
}

internal fun emailChallenge(answer: JsonObject): EmailChallenge {
    val id = answer.text("challengeId")?.takeIf { Regex("[a-f0-9]{48}").matches(it) }
        ?: throw RelayException("The server did not return an email challenge")
    // Defaults keep compatibility with servers predating configurable mail settings.
    val expiresIn = if (answer.containsKey("expiresIn")) (answer["expiresIn"] as? JsonPrimitive)?.intOrNull else 600
    val retryAfter = if (answer.containsKey("retryAfter")) (answer["retryAfter"] as? JsonPrimitive)?.intOrNull else 60
    if (expiresIn == null || expiresIn !in 1..3600 || retryAfter == null || retryAfter !in 0..86400)
        throw RelayException("The server returned invalid email verification timing")
    return EmailChallenge(id, expiresIn, retryAfter)
}

internal fun emailCodeBody(purpose: String, email: String?) = buildJsonObject {
    put("purpose", purpose)
    email?.let { put("email", it.trim()) }
}

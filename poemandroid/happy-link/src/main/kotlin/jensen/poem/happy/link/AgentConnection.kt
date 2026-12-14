package jensen.poem.happy.link

import kotlinx.serialization.Serializable

/** Why a connection to a computer's agent failed. [message] is for people. */
class AgentConnectionException(val reason: Reason) : Exception(reason.message) {
    enum class Reason(val message: String) {
        InvalidCode("This code is invalid. Generate a new one in Happy Agent."),
        UpdateRequired("Update Happy to use this code."),
        Expired("This code has expired. Generate a new one in Happy Agent."),
        Rejected("The connection was rejected. Generate a new code and compare the emoji again."),
        InvalidProof("The agent could not be verified. Generate a new code."),
        InvalidResponse("The agent returned an invalid response."),
        Unavailable("Could not reach the agent. Check its connection and try again."),
        Revoked("This device is no longer authorized. Connect the agent again."),
        Disabled("Phone pairing is turned off on this agent."),
        ProfileRequired("Add your name to keep using this server."),
        SignInRequired("Your sign-in to this server has expired. Sign in again."),
    }
}

/** What a connection to a computer's agent needs; kept Keystore-encrypted by the app. */
@Serializable
data class AgentConnectionCredentials(
    val address: String,
    val port: Int,
    val deviceId: String,
    val deviceToken: String,
    val publicUrl: String? = null,
    val tailcatAvailable: Boolean? = null,
    val oauth: OAuthCredential? = null,
) {
    override fun toString() = "AgentConnectionCredentials(deviceId=$deviceId, port=$port)"
}

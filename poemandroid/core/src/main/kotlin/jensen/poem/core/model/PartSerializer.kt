package jensen.poem.core.model

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.*

/** Stable wire tags no longer depend on the application's Kotlin package name. */
object PartSerializer : KSerializer<Part> {
    override val descriptor = buildClassSerialDescriptor("poem.message.part")

    override fun serialize(encoder: Encoder, value: Part) {
        val output = encoder as? JsonEncoder ?: throw SerializationException("Message parts require JSON")
        val (tag, payload) = when (value) {
            is Part.Text -> "text" to output.json.encodeToJsonElement(Part.Text.serializer(), value)
            is Part.Image -> "image" to output.json.encodeToJsonElement(Part.Image.serializer(), value)
            is Part.ToolCall -> "tool_call" to output.json.encodeToJsonElement(Part.ToolCall.serializer(), value)
            is Part.ToolResult -> "tool_result" to output.json.encodeToJsonElement(Part.ToolResult.serializer(), value)
            is Part.Thinking -> "thinking" to output.json.encodeToJsonElement(Part.Thinking.serializer(), value)
        }
        output.encodeJsonElement(JsonObject(mapOf("type" to JsonPrimitive(tag)) + payload.jsonObject))
    }

    override fun deserialize(decoder: Decoder): Part {
        val input = decoder as? JsonDecoder ?: throw SerializationException("Message parts require JSON")
        val objectValue = input.decodeJsonElement().jsonObject
        val tag = objectValue["type"]?.jsonPrimitive?.content
        val payload = JsonObject(objectValue - "type")
        return when (tag) {
            "text" -> input.json.decodeFromJsonElement(Part.Text.serializer(), payload)
            "image" -> input.json.decodeFromJsonElement(Part.Image.serializer(), payload)
            "tool_call" -> input.json.decodeFromJsonElement(Part.ToolCall.serializer(), payload)
            "tool_result" -> input.json.decodeFromJsonElement(Part.ToolResult.serializer(), payload)
            "thinking" -> input.json.decodeFromJsonElement(Part.Thinking.serializer(), payload)
            else -> throw SerializationException("Unknown message part type: $tag")
        }
    }
}

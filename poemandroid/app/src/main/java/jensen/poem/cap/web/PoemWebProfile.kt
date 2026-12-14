package jensen.poem.cap.web

/** One browser profile for this Poem installation. */
internal object PoemWebProfile {
    const val CURRENT = "poem"
    fun name(): String = CURRENT
}

package jensen.poem.cap.sandbox

/**
 * The host contract sources keep their existing symbol so their assertions remain byte-identical.
 * In instrumentation this is the production Android descriptor-based gate, never NioFdSys.
 */
internal val JVM_GATE = AndroidFdSys.gate

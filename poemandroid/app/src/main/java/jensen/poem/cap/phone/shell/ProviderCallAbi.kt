package jensen.poem.cap.phone.shell

/** Marshals the three IContentProvider.call signatures without resolving Android-12-only types. */
internal object ProviderCallAbi {
    fun call(
        provider: Any,
        sdk: Int,
        callingPackage: String,
        authority: String,
        method: String,
        extras: Any,
        attribution: () -> Any,
    ): Any? {
        val string = String::class.java
        return when {
            sdk >= 31 -> {
                val caller = attribution()
                provider.javaClass.getMethod("call", caller.javaClass, string, string, string, extras.javaClass)
                    .invoke(provider, caller, authority, method, null, extras)
            }
            sdk >= 30 -> provider.javaClass
                .getMethod("call", string, string, string, string, string, extras.javaClass)
                .invoke(provider, callingPackage, null, authority, method, null, extras)
            else -> provider.javaClass
                .getMethod("call", string, string, string, string, extras.javaClass)
                .invoke(provider, callingPackage, authority, method, null, extras)
        }
    }
}

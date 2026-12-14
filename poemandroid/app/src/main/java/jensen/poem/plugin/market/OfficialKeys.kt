package jensen.poem.plugin.market

/**
 * 内置的官方签名公钥表:keyId -> 公钥(Ed25519 原始 32 字节的小写 hex)。
 *
 * 这里只放公钥,绝不放私钥。keyId 必须等于 SHA-256(公钥原始 32 字节) 的小写 hex,
 * 测试 `OfficialKeysTest` 会校验这一点。官方私钥离线保管,不在仓库里。
 */
object OfficialKeys {
    /** 正式发布密钥(2026-11)的 keyId。 */
    const val OFFICIAL_KEY_ID = "6477402e0892e6783c2687de84b223880960fb82b56021a6b1c782b91cfc05de"

    /** 正式发布密钥的公钥 hex。 */
    const val OFFICIAL_PUBLIC_KEY_HEX = "15cb33aedc9e99c08d289a2041cf71f4304e31f9fb8f01fc2d4f1d3d9bc19eeb"

    val TRUSTED: Map<String, String> = mapOf(OFFICIAL_KEY_ID to OFFICIAL_PUBLIC_KEY_HEX)
}

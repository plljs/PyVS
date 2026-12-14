package jensen.poem.identity

import android.content.Context
import android.content.SharedPreferences

/** Stable Poem-owned storage, cryptographic, and Android component identifiers. */
internal object PoemIdentity {
    const val ACCESSIBILITY_SERVICE = "jensen.poem.a11y.PoemAccessibilityService"
    const val AI_CALLS = "poem_ai_calls"
    const val AI_CALL_COMPLETED = "poem_ai_call_completed"
    const val CALL = "poem-call"
    const val CALL_ACCESS = "poem_call_access"
    const val CALL_GREETING = "您好，我是 Poem 的 AI 电话助手。"
    const val CALL_HISTORY = "poem_call_history"
    const val CALL_HISTORY_KEY = "poem-call-history"
    const val CALL_INSTRUCTIONS = "poem_call_instructions"
    const val CALL_INSTRUCTIONS_KEY = "poem-call-instructions"
    const val CALL_REQUEST_TOKEN = "jensen.poem.CALL_REQUEST_TOKEN"
    const val CALL_SETTINGS = "poem_call_settings"
    const val CALL_STANDBY = "poem_call_standby"
    const val CALL_VOICE_PROFILES = "poem_call_voice_profiles"
    const val CALL_VOICE_PROFILES_KEY = "poem-call-voice-profiles"
    const val CAPSULE_TILE_SERVICE = "jensen.poem.capsule.CapsuleTileService"
    const val CLIP_BACKUP = "poem-clip-backup"
    const val DECISION_KEY = "poem-decision-key"
    const val LOCKED_DIAL = "poem-locked-dial"
    const val MEMORY = "poem-memory"
    const val LAUNCHER_NETWORK_UNAVAILABLE = "poemrun: network isolation unavailable"
    const val LAUNCHER_OK = "poemrun ok"
    const val OPEN_SCREEN_LABEL = "打开 Poem 的页面"
    const val PROACTIVE_CONTACTS = "poem-proactive-contacts"
    const val PROACTIVE_DIGEST = "poem-proactive-digest"
    const val PROACTIVE_JOURNAL = "poem-proactive-journal"
    const val NOTICE_LISTENER_SERVICE = "jensen.poem.proactive.NoticeListenerService"
    const val PROACTIVE_TOPICS = "poem-proactive-topics"
    const val SCHEDULE = "jensen.poem.SCHEDULE"
    const val SELF = "poem_self"
    const val SELF_FILE = "poem_self_file"
    const val SELF_FILE_CONVERSATION = "poem_self_file_conversation"
    const val SELF_FILE_NAME = "poem_self_file_name"
    const val SELF_LOGIN_HOST = "poem_self_login_host"
    const val SELF_NEW_TAB = "poem_self_new_tab"
    const val SELF_SCREEN = "poem_self_screen"
    const val SELF_SHOW = "poem_self_show"
    const val SELF_URL = "poem_self_url"
    const val SMS_LOGIN_PROFILES = "poem-sms-login-profiles"
    const val TRIGGER_ALARM_RECEIVER = "jensen.poem.task.TriggerAlarmReceiver"
    const val TASK_TRIGGER_ALARM = "jensen.poem.task.TRIGGER_ALARM"
    const val SANDBOX_COMMAND = "usr/local/bin/poem"
    const val SANDBOX_CONFIGURATION_MARKER = "etc/poem-configuration-v2"
    const val VOICE_WAKE = "poem_voice_wake"
    const val VOLC_REALTIME_CALLS = "poem-volc-realtime-calls"
    const val WEB_SEARCH_KEY = "poem-web-search-key"

    /** Open one Poem-owned preference file directly; unreleased builds have no legacy stores. */
    fun preferences(context: Context, name: String): SharedPreferences =
        context.applicationContext.getSharedPreferences(storageName(name), Context.MODE_PRIVATE)

    fun storageName(name: String): String {
        val normalized = name.replace('-', '_')
        return if (normalized.startsWith("poem_")) normalized else "poem_$normalized"
    }
}

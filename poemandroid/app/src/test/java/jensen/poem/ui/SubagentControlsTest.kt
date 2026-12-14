package jensen.poem.ui

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SubagentControlsTest {
    private fun agent(status: String, backgrounded: Boolean = true, output: String? = null) =
        SubagentItem("reviewer", "Reviewer", status, null, null, backgrounded, output, supportsInterrupt = true)

    @Test fun pausedAndInterruptedAliasesKeepRecoverableOperationsButPermanentStopDoesNot() {
        for (status in listOf("waiting", "waiting_for_message", "interrupted")) {
            assertTrue(SubagentControls.canResume(status))
            assertTrue(SubagentControls.canMessage(status))
            assertTrue(SubagentControls.canStop(status))
            assertFalse(SubagentControls.canInterrupt(agent(status)))
        }
        assertTrue(SubagentControls.canMessage("completed"))
        assertFalse(SubagentControls.canResume("completed"))
        for (status in listOf("failed", "stopped", "cancelled", "killed", "unknown")) {
            assertFalse(SubagentControls.canResume(status))
            assertFalse(SubagentControls.canMessage(status))
            assertFalse(SubagentControls.canStop(status))
        }
    }

    @Test fun pauseRequiresExplicitBackgroundBooleanAndAnExecutingWorker() {
        val parsed = parseSubagents(Json.parseToJsonElement("""{"capabilities":{"interrupt":true},"agents":[
            {"id":"old","status":"running"},
            {"id":"foreground","status":"running","backgrounded":false},
            {"id":"string","status":"running","backgrounded":"true"},
            {"id":"background","status":"working","backgrounded":true}
        ]}""").jsonObject)
        assertEquals(listOf(false, false, false, true), parsed.map(SubagentControls::canInterrupt))
        assertFalse(SubagentControls.canInterrupt(agent("pending")))
    }

    @Test fun oldOrMalformedDesktopCapabilitiesNeverExposeUnsupportedPause() {
        for (capability in listOf("", "\"capabilities\":null,", "\"capabilities\":{},", "\"capabilities\":{\"interrupt\":\"true\"},", "\"capabilities\":{\"interrupt\":false},")) {
            val parsed = parseSubagents(Json.parseToJsonElement("""{$capability"agents":[{"id":"old","status":"running","backgrounded":true}]}""").jsonObject)
            assertFalse(SubagentControls.canInterrupt(parsed.single()))
            assertTrue(SubagentControls.canMessage(parsed.single().status))
            assertTrue(SubagentControls.canStop(parsed.single().status))
        }
    }

    @Test fun oldAndMalformedStatusRecordsCannotInventAnAgentOrBackgroundCapability() {
        val parsed = parseSubagents(Json.parseToJsonElement("""{"agents":[null,3,{},
            {"id":42,"backgrounded":true}, {"id":" "},
            {"id":"legacy","name":null,"status":"completed","backgrounded":{}},
            {"id":"new","name":"","current_task":"review","output":"RESULT","status":null}
        ]}""").jsonObject)
        assertEquals(listOf("legacy", "new"), parsed.map { it.id })
        assertEquals("legacy", parsed[0].name)
        assertFalse(parsed[0].backgrounded)
        assertEquals("RESULT", parsed[1].output)
        assertEquals("", parsed[1].status)
    }

    @Test fun pausedThenCompletedWorkerStillObservesExternalResumeAndReopenWithoutSendingCommands() = runTest {
        val statuses = listOf("waiting", "waiting", "working", "completed", "completed", "running")
        var reads = 0
        var current = statuses[0]
        val histories = mutableListOf<String>()
        val observed = mutableListOf<String>()
        backgroundScope.launch {
            pollSubagentDetail(
                agent("waiting"),
                readAgent = { current = statuses[minOf(reads++, statuses.lastIndex)]; agent(current) },
                readTranscript = { current },
                isCurrent = { true }, onAgent = { observed += it.status },
                onTranscript = { histories += it }, onError = { assertEquals(null, it) },
            )
        }
        runCurrent()
        repeat(5) { advanceTimeBy(2_000); runCurrent() }
        assertEquals(statuses, observed)
        assertEquals(listOf("waiting", "working", "completed", "running"), histories)
        assertEquals(6, reads)
    }

    @Test fun changedFinalOutputRefreshesHistoryEvenWhenStateRemainsCompleted() = runTest {
        var output = "first"
        val histories = mutableListOf<String>()
        backgroundScope.launch {
            pollSubagentDetail(
                agent("completed"), { agent("completed", output = output) }, { output },
                { true }, {}, { histories += it }, {},
            )
        }
        runCurrent()
        advanceTimeBy(2_000); runCurrent()
        assertEquals(listOf("first"), histories)
        output = "settled"
        advanceTimeBy(2_000); runCurrent()
        assertEquals(listOf("first", "settled"), histories)
    }

    @Test fun quickExternalTurnWithIdenticalFinalMetadataStillReconcilesRetainedHistory() = runTest {
        var history = "old chat"
        val histories = mutableListOf<String>()
        backgroundScope.launch {
            pollSubagentDetail(
                agent("completed", output = "same answer"),
                { agent("completed", output = "same answer") }, { history },
                { true }, {}, { histories += it }, {},
            )
        }
        runCurrent()
        history = "old chat plus another completed turn with the same answer"
        repeat(14) { advanceTimeBy(2_000); runCurrent() }
        assertEquals(listOf("old chat"), histories)
        advanceTimeBy(2_000); runCurrent()
        assertEquals(listOf("old chat", history), histories)
    }

    @Test fun initialStatusFailureStillLoadsHistoryAndReportsTheFailureUntilRecovery() = runTest {
        var offline = true
        val histories = mutableListOf<String>()
        val errors = mutableListOf<String?>()
        backgroundScope.launch {
            pollSubagentDetail(
                agent("waiting"),
                { if (offline) error("status offline") else agent("running") },
                { "retained chat" }, { true }, {}, { histories += it }, { errors += it?.message },
            )
        }
        runCurrent()
        assertEquals(listOf("retained chat"), histories)
        assertEquals(listOf("status offline"), errors)
        offline = false
        advanceTimeBy(2_000); runCurrent()
        assertEquals(listOf("status offline", null), errors)
        assertEquals(2, histories.size)
    }

    @Test fun unchangedTerminalHistoryFailureRetriesRatherThanCachingAnEmptySuccess() = runTest {
        var reads = 0
        val histories = mutableListOf<String>()
        val errors = mutableListOf<String?>()
        backgroundScope.launch {
            pollSubagentDetail(
                agent("completed"), { agent("completed") },
                { if (reads++ == 0) error("transcript offline") else "RESULT" },
                { true }, {}, { histories += it }, { errors += it?.message },
            )
        }
        runCurrent()
        advanceTimeBy(2_000); runCurrent()
        advanceTimeBy(2_000); runCurrent()
        assertEquals(2, reads)
        assertEquals(listOf("RESULT"), histories)
        assertEquals(listOf("transcript offline", null, null), errors)
    }

    @Test fun cancelledReadDoesNotBecomeAnErrorOrPublishLateState() = runTest {
        val gate = CompletableDeferred<SubagentItem>()
        val observed = mutableListOf<SubagentItem>()
        val errors = mutableListOf<Exception?>()
        val task = backgroundScope.launch {
            pollSubagentDetail(agent("running"), { gate.await() }, { "history" }, { true },
                { observed += it }, { error("cancelled read must not fetch transcript") }, { errors += it })
        }
        runCurrent()
        task.cancelAndJoin()
        gate.complete(agent("completed"))
        runCurrent()
        assertTrue(observed.isEmpty())
        assertTrue(errors.isEmpty())
    }

    @Test fun aReadStartedBeforeAnActionCannotOverwriteItsNewState() = runTest {
        val gate = CompletableDeferred<SubagentItem>()
        var epoch = 0
        val observed = mutableListOf<SubagentItem>()
        backgroundScope.launch {
            pollSubagentDetail(agent("running"), { gate.await() }, { error("stale transcript fetch") },
                { epoch == 0 }, { observed += it }, {}, { error("stale error callback") })
        }
        runCurrent()
        epoch++
        gate.complete(agent("running"))
        runCurrent()
        assertTrue(observed.isEmpty())
    }

    @Test fun aTranscriptStartedBeforeAnActionCannotReplaceItsRetainedChat() = runTest {
        val gate = CompletableDeferred<String>()
        var epoch = 0
        val histories = mutableListOf<String>()
        backgroundScope.launch {
            pollSubagentDetail(agent("running"), { agent("running") }, { gate.await() },
                { epoch == 0 }, {}, { histories += it }, { error("stale error callback") })
        }
        runCurrent()
        epoch++
        gate.complete("stale history")
        runCurrent()
        assertTrue(histories.isEmpty())
    }
}
